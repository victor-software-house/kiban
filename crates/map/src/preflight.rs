//! Sub-30 ms pre-write gate (`kiban preflight`): clashes, snippet clones,
//! declared and zero-config observed boundary previews, and blast radius.

#[cfg(test)]
mod tests;

use std::{fmt::Write as _, slice, time::Instant};

use kiban_index::WorkspaceIndex;
use serde::Serialize;

use crate::{
    collisions::{SymbolClashCandidate, find_clashes_for_query},
    config::{CollisionConfig, MapConfig, PreflightConfig},
    graph::{BlastRadiusReport, ReferenceGraph, file_module_key, suggest_hoist_module},
};

/// Whether the workspace index was served from warm cache or built cold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheWarmth {
    /// Loaded from the persisted index cache with zero or incremental updates.
    Warm,
    /// Built from scratch during this preflight invocation.
    Cold,
}

/// Input arguments for a [`run_preflight`] check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightQuery {
    /// Repository-relative path where the proposed symbol or edit lives.
    pub target: String,
    /// Proposed or edited symbol name.
    pub name: String,
    /// Optional proposed signature for arity matching.
    pub signature: Option<String>,
    /// Optional candidate code snippet for clone and import preview.
    pub snippet: Option<String>,
}

/// One snippet clone match attached by the CLI/engine clone runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SnippetCloneMatch {
    /// Matching file path in the workspace.
    pub path: String,
    /// 1-based start line of the matched fragment.
    pub line: usize,
    /// Clone tier (`tier1`, `tier2`, or `tier3`).
    pub tier: String,
    /// Suggested shared copy or reuse guidance.
    pub canonical_hint: String,
}

/// One declared or zero-config observed module boundary crossing warning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoundaryWarning {
    /// Source module or crate (`--target` module).
    pub from_module: String,
    /// Destination module or crate implied by a helper or import.
    pub to_module: String,
    /// Warning source (`declared` or `observed`).
    pub source: String,
    /// Human-readable explanation.
    pub message: String,
}

/// Structured output returned by `kiban preflight`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreflightReport {
    /// Target file path checked.
    pub target: String,
    /// Symbol name checked.
    pub name: String,
    /// Whether the workspace index was warm or cold.
    pub cache_status: CacheWarmth,
    /// Total elapsed wall time in microseconds.
    pub elapsed_micros: u64,
    /// Cross-case symbol and signature clash matches.
    pub collisions: Vec<SymbolClashCandidate>,
    /// Optional snippet clone matches with shared-copy hints.
    pub snippet_clones: Vec<SnippetCloneMatch>,
    /// Declared and zero-config observed boundary crossing warnings.
    pub boundary_warnings: Vec<BoundaryWarning>,
    /// Caller impact when `--name` matches an existing symbol in `--target`.
    pub blast_radius: BlastRadiusReport,
    /// Suggested lowest shared non-cyclic crate or module for hoisting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoist_hint: Option<String>,
}

/// Runs the preflight gate over `index` and returns a [`PreflightReport`].
#[must_use]
pub fn run_preflight(
    index: &WorkspaceIndex,
    query: &PreflightQuery,
    map_cfg: &MapConfig,
    collision_cfg: &CollisionConfig,
    preflight_cfg: &PreflightConfig,
    cache_status: CacheWarmth,
    snippet_clones: Vec<SnippetCloneMatch>,
) -> PreflightReport {
    let start = Instant::now();
    let target_norm = query.target.trim_start_matches("./");
    let target_module = file_module_key(target_norm);

    let graph = ReferenceGraph::build(index, map_cfg, slice::from_ref(&query.name));
    let collisions = find_clashes_for_query(
        index,
        &graph,
        &query.name,
        query.signature.as_deref(),
        Some(target_norm),
        collision_cfg,
        preflight_cfg.max_results,
    );

    let boundary_warnings = evaluate_boundary_warnings(
        index,
        &graph,
        &target_module,
        &collisions,
        query.snippet.as_deref(),
        preflight_cfg,
    );

    let exists_in_target = index
        .get_by_path(target_norm)
        .is_some_and(|entry| entry.symbols.iter().any(|sym| sym.name == query.name));
    let blast_radius = if exists_in_target {
        graph.blast_radius(
            target_norm,
            &query.name,
            preflight_cfg.blast_radius_max_depth,
        )
    } else {
        BlastRadiusReport::default()
    };

    let hoist_hint = compute_hoist_hint(&target_module, &collisions, &blast_radius, &graph);
    let elapsed_micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    PreflightReport {
        target: target_norm.to_owned(),
        name: query.name.clone(),
        cache_status,
        elapsed_micros,
        collisions,
        snippet_clones: snippet_clones
            .into_iter()
            .take(preflight_cfg.max_results)
            .collect(),
        boundary_warnings,
        blast_radius,
        hoist_hint,
    }
}

fn evaluate_boundary_warnings(
    index: &WorkspaceIndex,
    graph: &ReferenceGraph<'_>,
    target_module: &str,
    collisions: &[SymbolClashCandidate],
    snippet: Option<&str>,
    preflight_cfg: &PreflightConfig,
) -> Vec<BoundaryWarning> {
    let mut implied_modules: Vec<String> = Vec::new();
    for hit in collisions {
        if !hit.module.is_empty() && hit.module != target_module {
            implied_modules.push(hit.module.clone());
        }
    }
    if let Some(code) = snippet {
        for imported in extract_snippet_module_hints(code, index) {
            if imported != target_module {
                implied_modules.push(imported);
            }
        }
    }
    implied_modules.sort();
    implied_modules.dedup();

    let mut boundary_warnings = Vec::new();
    for dest_mod in &implied_modules {
        let mut hit_declared = false;
        for rule in &preflight_cfg.declared_boundaries {
            if matches_module_prefix(target_module, &rule.from)
                && rule
                    .deny
                    .iter()
                    .any(|denied| matches_module_prefix(dest_mod, denied))
            {
                let note = rule
                    .reason
                    .as_deref()
                    .unwrap_or("forbidden by declared boundary policy");
                boundary_warnings.push(BoundaryWarning {
                    from_module: target_module.to_owned(),
                    to_module: dest_mod.clone(),
                    source: "declared".to_owned(),
                    message: format!(
                        "declared boundary denies {target_module} -> {dest_mod}: {note}"
                    ),
                });
                hit_declared = true;
            }
        }
        if !hit_declared
            && preflight_cfg.observed_boundaries
            && !target_module.is_empty()
            && !graph.has_observed_module_edge(target_module, dest_mod)
        {
            boundary_warnings.push(BoundaryWarning {
                from_module: target_module.to_owned(),
                to_module: dest_mod.clone(),
                source: "observed".to_owned(),
                message: format!(
                    "new module edge {target_module} -> {dest_mod} has zero prior references in the repo"
                ),
            });
        }
    }
    boundary_warnings
}

fn compute_hoist_hint(
    target_module: &str,
    collisions: &[SymbolClashCandidate],
    blast_radius: &BlastRadiusReport,
    graph: &ReferenceGraph<'_>,
) -> Option<String> {
    let mut participants = Vec::new();
    if !target_module.is_empty() {
        participants.push(target_module.to_owned());
    }
    for hit in collisions.iter().take(3) {
        if !hit.module.is_empty() && !participants.contains(&hit.module) {
            participants.push(hit.module.clone());
        }
    }
    for affected in &blast_radius.affected_modules {
        if !participants.contains(affected) {
            participants.push(affected.clone());
        }
    }
    if participants.len() >= 2 {
        suggest_hoist_module(&participants, &graph.module_edges)
    } else {
        None
    }
}

/// Renders a [`PreflightReport`] in concise human-readable text.
#[must_use]
pub fn render_preflight_text(report: &PreflightReport) -> String {
    let mut out = String::new();
    let warmth = match report.cache_status {
        CacheWarmth::Warm => "warm",
        CacheWarmth::Cold => "cold",
    };
    let _ = writeln!(
        out,
        "preflight {}::{} ({warmth}, {} us)",
        report.target, report.name, report.elapsed_micros
    );

    if report.collisions.is_empty() {
        let _ = writeln!(out, "  collisions: none");
    } else {
        let _ = writeln!(out, "  collisions ({}):", report.collisions.len());
        for hit in &report.collisions {
            let _ = writeln!(
                out,
                "    - {} at {}:L{} [score {:.2}, {} callers, {}]: {}",
                hit.symbol.name,
                hit.path,
                hit.symbol.line,
                hit.score,
                hit.fan_in,
                hit.module,
                hit.symbol.signature
            );
        }
    }

    if !report.snippet_clones.is_empty() {
        let _ = writeln!(out, "  snippet clones ({}):", report.snippet_clones.len());
        for clone in &report.snippet_clones {
            let _ = writeln!(
                out,
                "    - {}:L{} [{}] {}",
                clone.path, clone.line, clone.tier, clone.canonical_hint
            );
        }
    }

    if !report.boundary_warnings.is_empty() {
        let _ = writeln!(
            out,
            "  boundary warnings ({}):",
            report.boundary_warnings.len()
        );
        for warn in &report.boundary_warnings {
            let _ = writeln!(out, "    - [{}] {}", warn.source, warn.message);
        }
    }

    if !report.blast_radius.direct_callers.is_empty()
        || !report.blast_radius.indirect_callers.is_empty()
    {
        let _ = writeln!(
            out,
            "  blast radius: {} direct, {} indirect callers across {} modules ({} test files)",
            report.blast_radius.direct_callers.len(),
            report.blast_radius.indirect_callers.len(),
            report.blast_radius.affected_modules.len(),
            report.blast_radius.test_files.len()
        );
        for caller in &report.blast_radius.direct_callers {
            let _ = writeln!(out, "    direct: {caller}");
        }
        for caller in &report.blast_radius.indirect_callers {
            let _ = writeln!(out, "    indirect: {caller}");
        }
    }

    if let Some(hoist) = &report.hoist_hint {
        let _ = writeln!(out, "  hoist hint: move shared helper to {hoist}");
    }

    out
}

fn matches_module_prefix(module: &str, pattern: &str) -> bool {
    let norm = pattern.trim_matches('/');
    module == norm || module.starts_with(&format!("{norm}/"))
}

fn extract_snippet_module_hints(snippet: &str, index: &WorkspaceIndex) -> Vec<String> {
    let mut known_modules: Vec<String> = index
        .entries()
        .map(|e| file_module_key(&e.path))
        .filter(|m| !m.is_empty())
        .collect();
    known_modules.sort();
    known_modules.dedup();

    let mut matched = Vec::new();
    for line in snippet.lines() {
        let trimmed = line.trim();
        let is_import_line = trimmed.starts_with("use ")
            || trimmed.starts_with("import ")
            || trimmed.starts_with("from ")
            || trimmed.contains("require(");
        if !is_import_line {
            continue;
        }
        let normalized_line = trimmed.replace('_', "-");
        for module in &known_modules {
            let leaf = module.rsplit('/').next().unwrap_or(module.as_str());
            let leaf_under = leaf.replace('-', "_");
            if trimmed.contains(module.as_str())
                || trimmed.contains(&leaf_under)
                || normalized_line.contains(leaf)
            {
                matched.push(module.clone());
            }
        }
    }
    matched.sort();
    matched.dedup();
    matched
}
