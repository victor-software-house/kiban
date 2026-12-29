//! Cycle-safe auto-import ranker using `kiban-arch` graph checks and
//! `protected` rules.

#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, VecDeque};

use kiban_core::{error::KibanError, plan::AutoImportConfig};
use serde::{Deserialize, Serialize};

use super::ModuleGraph;
pub use super::exports::{CanonicalExportIndex, CanonicalSymbolGroup, ExportCandidate};
use crate::{
    config::{ArchConfig, ProtectedRule},
    contracts::{matches_any_pattern, pattern_matches, protected_violates},
    cycles::kosaraju_scc,
};

/// One ranked auto-import choice for a file and symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedImportCandidate {
    /// Export path, symbol name, source file, and barrel flag.
    pub candidate: ExportCandidate,
    /// Relative import path from the importing file.
    pub import_specifier: String,
    /// True if this import would make or join a cycle.
    pub creates_cycle: bool,
    /// True if this import breaks a `protected` rule.
    pub violates_protected: bool,
    /// True if this file is an allowed `protected` entry point.
    pub is_protected_facade: bool,
    /// Final rank score; higher wins.
    pub score: f64,
    /// Notes showing how `score` was built.
    pub reasons: Vec<String>,
}

/// Output from [`rank_auto_imports`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AutoImportRankResult {
    /// Choices sorted from best to worst.
    pub ranked: Vec<RankedImportCandidate>,
    /// Cyclic barrels skipped since a clean choice exists.
    pub skipped_cyclic: Vec<String>,
}

/// Reach index over the condensed graph from `kiban-arch` Kosaraju components.
#[derive(Debug, Clone)]
pub struct SccReachability {
    comp_of: Vec<usize>,
    comp_sizes: Vec<usize>,
    cond_adj: Vec<Vec<usize>>,
}

impl SccReachability {
    /// Builds component IDs and condensed edges for live edges in `graph`.
    #[must_use]
    pub fn from_graph(graph: &ModuleGraph) -> Self {
        let n = graph.nodes.len();
        let mut adj = vec![Vec::new(); n];
        let mut rev = vec![Vec::new(); n];
        for edge in &graph.edges {
            if edge.is_dev || edge.raw_specifier.starts_with("mod::") {
                continue;
            }
            if let Some(row) = adj.get_mut(edge.from) {
                row.push(edge.to);
            }
            if let Some(row) = rev.get_mut(edge.to) {
                row.push(edge.from);
            }
        }

        let sccs = kosaraju_scc(n, &adj, &rev);
        let mut comp_of = vec![0usize; n];
        let mut comp_sizes = Vec::with_capacity(sccs.len());
        for (comp_id, members) in sccs.iter().enumerate() {
            comp_sizes.push(members.len());
            for &node in members {
                if let Some(slot) = comp_of.get_mut(node) {
                    *slot = comp_id;
                }
            }
        }

        let mut cond_sets: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); sccs.len()];
        for (u, neighbors) in adj.iter().enumerate() {
            let cu = comp_of.get(u).copied().unwrap_or(0);
            for &v in neighbors {
                let cv = comp_of.get(v).copied().unwrap_or(0);
                if cu != cv
                    && let Some(set) = cond_sets.get_mut(cu)
                {
                    set.insert(cv);
                }
            }
        }
        let cond_adj: Vec<Vec<usize>> = cond_sets
            .into_iter()
            .map(|set| set.into_iter().collect())
            .collect();

        Self {
            comp_of,
            comp_sizes,
            cond_adj,
        }
    }

    /// Returns `true` if `from` can reach `target` along live edges.
    #[must_use]
    pub fn can_reach(&self, from: usize, target: usize) -> bool {
        let (Some(&start_comp), Some(&goal_comp)) =
            (self.comp_of.get(from), self.comp_of.get(target))
        else {
            return false;
        };
        if start_comp == goal_comp {
            from != target && self.comp_sizes.get(start_comp).copied().unwrap_or(0) >= 2
        } else {
            let mut visited = BTreeSet::new();
            let mut queue = VecDeque::from([start_comp]);
            visited.insert(start_comp);
            while let Some(cur) = queue.pop_front() {
                for &next in self.cond_adj.get(cur).map_or(&[][..], Vec::as_slice) {
                    if next == goal_comp {
                        return true;
                    }
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
            false
        }
    }

    /// Returns `true` if adding `importing -> candidate` makes a cycle.
    #[must_use]
    pub fn would_create_cycle(&self, importing: usize, candidate: usize) -> bool {
        importing == candidate || self.can_reach(candidate, importing)
    }
}

/// Ranks auto-import choices for `symbol_name` in `importing_file`.
///
/// It checks path globs, cycles, `protected` rules, direct files vs barrels,
/// and short relative paths.
///
/// # Errors
///
/// Returns [`KibanError`] when `config` is invalid.
pub fn rank_auto_imports(
    graph: &ModuleGraph,
    exports: &CanonicalExportIndex,
    arch_config: &ArchConfig,
    config: &AutoImportConfig,
    importing_file: &str,
    symbol_name: &str,
) -> Result<AutoImportRankResult, KibanError> {
    config.validate()?;
    let candidates = exports.candidates_for_symbol(symbol_name);
    if candidates.is_empty() {
        return Ok(AutoImportRankResult::default());
    }

    let scc = SccReachability::from_graph(graph);
    let ctx = RankContext {
        graph,
        scc: &scc,
        arch_config,
        config,
        importing_file,
        importing_id: graph.id_for_path(importing_file),
    };

    let mut evaluated: Vec<RankedImportCandidate> = candidates
        .iter()
        .filter(|cand| cand.module_path != importing_file)
        .map(|cand| score_candidate(&ctx, cand))
        .collect();

    let has_acyclic = evaluated.iter().any(|cand| !cand.creates_cycle);
    let mut skipped_cyclic = Vec::new();
    if config.avoid_scc_cycles && has_acyclic {
        let mut kept = Vec::with_capacity(evaluated.len());
        for cand in evaluated {
            if cand.creates_cycle && cand.candidate.is_barrel {
                skipped_cyclic.push(cand.candidate.module_path);
            } else {
                kept.push(cand);
            }
        }
        evaluated = kept;
    }

    evaluated.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.import_specifier.len().cmp(&b.import_specifier.len()))
            .then_with(|| a.import_specifier.cmp(&b.import_specifier))
            .then_with(|| a.candidate.module_path.cmp(&b.candidate.module_path))
    });
    skipped_cyclic.sort();
    skipped_cyclic.dedup();

    Ok(AutoImportRankResult {
        ranked: evaluated,
        skipped_cyclic,
    })
}

struct RankContext<'a> {
    graph: &'a ModuleGraph,
    scc: &'a SccReachability,
    arch_config: &'a ArchConfig,
    config: &'a AutoImportConfig,
    importing_file: &'a str,
    importing_id: Option<usize>,
}

fn score_candidate(ctx: &RankContext<'_>, cand: &ExportCandidate) -> RankedImportCandidate {
    let config = ctx.config;
    let arch_config = ctx.arch_config;
    let importing_file = ctx.importing_file;
    let weights = &config.rank_weights;
    let mut score = 0.0;
    let mut reasons = Vec::new();

    if let Some(pref_idx) = config
        .preferred_paths
        .iter()
        .position(|pat| pattern_matches(pat, &cand.module_path))
    {
        let order_bonus = f64::from(u32::try_from(pref_idx).unwrap_or(0)) * 0.01;
        score += (weights.explicit_rule - order_bonus).max(0.0);
        reasons.push("preferred_paths match".to_owned());
    }
    if config
        .avoided_paths
        .iter()
        .any(|pat| pattern_matches(pat, &cand.module_path))
    {
        score -= weights.explicit_rule;
        reasons.push("avoided_paths penalty".to_owned());
    }

    let creates_cycle = match (ctx.importing_id, ctx.graph.id_for_path(&cand.module_path)) {
        (Some(imp_id), Some(cand_id)) => ctx.scc.would_create_cycle(imp_id, cand_id),
        _ => false,
    };
    if config.avoid_scc_cycles && creates_cycle {
        score -= weights.cycle_penalty;
        reasons.push("creates SCC cycle".to_owned());
    }

    let violates_protected = arch_config
        .protected
        .iter()
        .any(|rule| protected_violates(rule, importing_file, &cand.module_path));
    let is_protected_facade = !violates_protected
        && !creates_cycle
        && arch_config.protected.iter().any(|rule| {
            is_facade_for_protected_symbol(
                rule,
                importing_file,
                &cand.module_path,
                &cand.canonical_declaring_path,
            )
        });
    if violates_protected {
        score -= weights.protected_entrypoint;
        reasons.push("violates protected boundary".to_owned());
    }
    if is_protected_facade {
        score += weights.protected_entrypoint;
        reasons.push("protected facade entrypoint".to_owned());
    }

    if config.prefer_direct_over_barrel && !cand.is_barrel && !violates_protected {
        score += weights.direct_over_barrel;
        reasons.push("direct declaring module".to_owned());
    }

    let import_specifier = compute_import_specifier(importing_file, &cand.module_path);
    let depth = import_specifier
        .split(['/', ':'])
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .count();
    let depth_f = f64::from(u32::try_from(depth).unwrap_or(u32::MAX));
    score = depth_f.mul_add(-weights.path_depth_penalty, score);

    RankedImportCandidate {
        candidate: cand.clone(),
        import_specifier,
        creates_cycle,
        violates_protected,
        is_protected_facade,
        score,
        reasons,
    }
}

fn is_facade_for_protected_symbol(
    rule: &ProtectedRule,
    importing_file: &str,
    candidate_path: &str,
    declaring_path: &str,
) -> bool {
    let root_dir = format!("{}/", rule.root.trim_end_matches('/'));
    let decl_inside = pattern_matches(&rule.root, declaring_path)
        || declaring_path == rule.root
        || declaring_path.starts_with(&root_dir);
    let importer_inside = pattern_matches(&rule.root, importing_file)
        || importing_file == rule.root
        || importing_file.starts_with(&root_dir);
    decl_inside && !importer_inside && matches_any_pattern(&rule.facade, candidate_path)
}

/// Builds a relative import path from `from_file` to `to_file`.
#[must_use]
pub fn compute_import_specifier(from_file: &str, to_file: &str) -> String {
    let from_dir = from_file.rsplit_once('/').map_or("", |(dir, _)| dir);
    let from_parts: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let stripped_to = strip_source_extension(to_file);
    let to_parts: Vec<&str> = stripped_to.split('/').filter(|s| !s.is_empty()).collect();

    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let up_count = from_parts.len().saturating_sub(common);
    let mut rel_parts: Vec<String> = Vec::new();
    if up_count == 0 {
        rel_parts.push(".".to_owned());
    } else {
        for _ in 0..up_count {
            rel_parts.push("..".to_owned());
        }
    }
    for seg in to_parts.get(common..).unwrap_or(&[]) {
        rel_parts.push((*seg).to_owned());
    }
    rel_parts.join("/")
}

fn strip_source_extension(path: &str) -> &str {
    path.strip_suffix(".tsx")
        .or_else(|| path.strip_suffix(".ts"))
        .or_else(|| path.strip_suffix(".mts"))
        .or_else(|| path.strip_suffix(".cts"))
        .or_else(|| path.strip_suffix(".js"))
        .or_else(|| path.strip_suffix(".rs"))
        .unwrap_or(path)
}
