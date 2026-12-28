//! In-memory layer and cycle checks for `extract-to-file`.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{EditPlan, Severity},
};
use kiban_index::{FileIndexEntry, IndexConfig, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};
use serde::{Deserialize, Serialize};

use crate::{
    config::ArchConfig,
    contracts::evaluate_contracts,
    cycles::{CycleReport, cycle_diagnostics, detect_module_cycles},
    graph::{ModuleGraph, StubEdgeCache},
};

/// Result of checking an [`EditPlan`] against `kiban-arch` layer and cycle
/// rules before disk writes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryCheckResult {
    /// `layers`, `forbidden`, `independence`, `protected`, or `cycle` findings
    /// caused by the move.
    pub violations: Vec<Diagnostic>,
    /// Cycles added to the post-edit graph.
    pub new_cycles: Vec<CycleReport>,
}

impl BoundaryCheckResult {
    /// Returns `true` when the move adds no findings or cycles.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.violations.is_empty() && self.new_cycles.is_empty()
    }
}

/// Applies `edit_plan` in memory to `baseline_sources`.
/// Checks `kiban-arch` rules and module cycles before and after the move.
///
/// # Errors
///
/// Fails with [`KibanError`] when hash checks fail or a rule pattern is bad.
pub fn simulate_extract_boundaries(
    baseline_sources: &BTreeMap<String, String>,
    edit_plan: &EditPlan,
    arch_config: &ArchConfig,
) -> Result<BoundaryCheckResult, KibanError> {
    let mut updated_sources = baseline_sources.clone();
    for file_plan in &edit_plan.files {
        let rel = normalize_rel_path(&file_plan.file_path);
        let original = if file_plan.is_new_file {
            ""
        } else {
            baseline_sources.get(&rel).map_or("", String::as_str)
        };
        let next = file_plan.apply_to_str(original)?;
        updated_sources.insert(rel, next);
    }

    let baseline_entries = index_sources(baseline_sources);
    let updated_entries = index_sources(&updated_sources);

    let mut base_cache = StubEdgeCache::default();
    let base_graph =
        ModuleGraph::build_from_sources(baseline_sources, &baseline_entries, &mut base_cache);
    let mut next_cache = StubEdgeCache::default();
    let next_graph =
        ModuleGraph::build_from_sources(&updated_sources, &updated_entries, &mut next_cache);

    let (base_diags, _) = evaluate_contracts(&base_graph, arch_config)?;
    let (next_diags, _) = evaluate_contracts(&next_graph, arch_config)?;

    let base_keys: BTreeSet<(String, String, String)> = base_diags
        .iter()
        .filter(|d| is_extract_boundary_rule(&d.rule_id))
        .map(diag_identity)
        .collect();

    let mut violations: Vec<Diagnostic> = next_diags
        .into_iter()
        .filter(|d| is_extract_boundary_rule(&d.rule_id))
        .filter(|d| !base_keys.contains(&diag_identity(d)))
        .collect();

    let base_cycles = detect_module_cycles(&base_graph, arch_config);
    let next_cycles = detect_module_cycles(&next_graph, arch_config);
    let base_cycle_sets: BTreeSet<Vec<String>> =
        base_cycles.into_iter().map(|c| c.member_paths).collect();
    let new_cycles: Vec<CycleReport> = next_cycles
        .into_iter()
        .filter(|c| !base_cycle_sets.contains(&c.member_paths))
        .collect();

    if !new_cycles.is_empty() {
        let cycle_sev = if arch_config.cycle_severity == Severity::Off {
            Severity::Error
        } else {
            arch_config.cycle_severity
        };
        violations.extend(cycle_diagnostics(&new_cycles, cycle_sev));
    }

    Ok(BoundaryCheckResult {
        violations,
        new_cycles,
    })
}

fn index_sources(sources: &BTreeMap<String, String>) -> Vec<FileIndexEntry> {
    let mut parser = Parser::new();
    let idx_cfg = IndexConfig::default();
    let mut entries = Vec::with_capacity(sources.len());

    for (path, text) in sources {
        let Some(lang) = Language::detect(Path::new(path), text.as_bytes()) else {
            continue;
        };
        let Some(grammar) = lang.try_grammar() else {
            continue;
        };
        if parser.set_language(&grammar).is_err() {
            continue;
        }
        if let Some(tree) = parser.parse(text.as_bytes(), None) {
            entries.push(extract_file_entry(
                path,
                lang,
                &tree,
                text.as_bytes(),
                &idx_cfg,
            ));
        }
    }
    entries
}

fn is_extract_boundary_rule(rule_id: &str) -> bool {
    matches!(
        rule_id,
        "arch/layer" | "arch/forbidden" | "arch/independence" | "arch/protected"
    )
}

fn diag_identity(diag: &Diagnostic) -> (String, String, String) {
    (
        diag.rule_id.clone(),
        diag.path.clone(),
        diag.message.clone(),
    )
}

fn normalize_rel_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
