//! Zero-dep Compressed Sparse Row (CSR) reference graph and Personalized
//! `PageRank` over [`WorkspaceIndex`].

#[cfg(test)]
mod tests;

use std::{
    cmp::Ordering,
    collections::{HashMap, VecDeque},
};

use kiban_index::{FileIndexEntry, WorkspaceIndex};
use serde::Serialize;

use crate::{collisions::split_identifier_stems, config::MapConfig};

/// Compressed Sparse Row (CSR) directed weighted graph.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CsrGraph {
    /// Number of vertices.
    pub node_count: usize,
    /// Row pointer array of length `node_count + 1`.
    pub row_offsets: Vec<usize>,
    /// Target vertex indices grouped by source vertex.
    pub col_indices: Vec<usize>,
    /// Edge weights parallel to `col_indices`.
    pub weights: Vec<f64>,
    /// Precomputed outgoing weight sum for each source vertex.
    pub out_weight_sums: Vec<f64>,
}

impl CsrGraph {
    /// Builds a CSR graph from sorted or unsorted weighted edges `(src, dst,
    /// w)`.
    #[must_use]
    pub fn from_edges(node_count: usize, edges: &[(usize, usize, f64)]) -> Self {
        let mut sorted: Vec<(usize, usize, f64)> = edges
            .iter()
            .copied()
            .filter(|&(u, v, w)| u < node_count && v < node_count && w > 0.0 && w.is_finite())
            .collect();
        sorted.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        // Coalesce parallel edges between the same (u, v) pair.
        let mut merged: Vec<(usize, usize, f64)> = Vec::with_capacity(sorted.len());
        for (u, v, w) in sorted {
            if let Some(last) = merged.last_mut()
                && last.0 == u
                && last.1 == v
            {
                last.2 += w;
            } else {
                merged.push((u, v, w));
            }
        }

        let mut row_offsets = vec![0usize; node_count + 1];
        for &(u, _, _) in &merged {
            if let Some(slot) = row_offsets.get_mut(u + 1) {
                *slot += 1;
            }
        }
        for idx in 1..=node_count {
            let prev = row_offsets.get(idx - 1).copied().unwrap_or(0);
            if let Some(slot) = row_offsets.get_mut(idx) {
                *slot += prev;
            }
        }

        let mut col_indices = Vec::with_capacity(merged.len());
        let mut weights = Vec::with_capacity(merged.len());
        let mut out_weight_sums = vec![0.0f64; node_count];
        for (u, v, w) in merged {
            col_indices.push(v);
            weights.push(w);
            if let Some(sum) = out_weight_sums.get_mut(u) {
                *sum += w;
            }
        }

        Self {
            node_count,
            row_offsets,
            col_indices,
            weights,
            out_weight_sums,
        }
    }

    /// Returns the outgoing edges `(dst, weight)` for vertex `src`.
    #[must_use]
    pub fn neighbors(&self, src: usize) -> (&[usize], &[f64]) {
        let start = self.row_offsets.get(src).copied().unwrap_or(0);
        let end = self.row_offsets.get(src + 1).copied().unwrap_or(start);
        let cols = self.col_indices.get(start..end).unwrap_or(&[]);
        let ws = self.weights.get(start..end).unwrap_or(&[]);
        (cols, ws)
    }
}

/// Repository file path paired with its Personalized `PageRank` score.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileRank {
    /// Repository-relative POSIX path.
    pub path: String,
    /// Personalized `PageRank` score in `[0.0, 1.0]`.
    pub score: f64,
}

/// One file ranked by Personalized `PageRank`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RankedFile {
    /// File path and Personalized `PageRank` score.
    #[serde(flatten)]
    pub rank: FileRank,
    /// Distinct calling files pointing into symbols defined here.
    pub fan_in: usize,
}

/// Caller impact report for an existing symbol inside a target file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BlastRadiusReport {
    /// Direct calling files referencing the symbol or target file.
    pub direct_callers: Vec<String>,
    /// Transitive indirect calling files up to `max_depth`.
    pub indirect_callers: Vec<String>,
    /// Distinct affected modules or crates.
    pub affected_modules: Vec<String>,
    /// Affected test files among direct and indirect callers.
    pub test_files: Vec<String>,
}

/// Indexed file-level reference graph and symbol caller statistics.
#[derive(Debug, Clone)]
pub struct ReferenceGraph<'a> {
    /// Indexed file entries ordered deterministically by path.
    pub files: Vec<&'a FileIndexEntry>,
    /// Directed CSR graph with edges `caller -> definer`.
    pub csr: CsrGraph,
    /// Distinct calling file count per `(file_idx, symbol_name)`.
    pub symbol_callers: HashMap<(usize, String), Vec<usize>>,
    /// Observed directed module edges `(from_module, to_module)`.
    pub module_edges: Vec<(String, String)>,
    /// Reverse caller links (`definer -> callers`) for impact walks.
    blast_reverse: Vec<Vec<usize>>,
}

impl<'a> ReferenceGraph<'a> {
    /// Builds a weighted CSR caller-to-definer graph from `index`.
    ///
    /// Computes `ref_scale = sqrt(num_refs)` once per symbol outside the
    /// definer loop so multi-definer symbols keep stable edge weights.
    #[must_use]
    pub fn build(
        index: &'a WorkspaceIndex,
        config: &MapConfig,
        mentioned_symbols: &[String],
    ) -> Self {
        let mut files: Vec<&'a FileIndexEntry> = index.entries().collect();
        files.sort_unstable_by(|a, b| a.path.cmp(&b.path));

        let node_count = files.len();
        if node_count == 0 {
            return Self {
                files,
                csr: CsrGraph::default(),
                symbol_callers: HashMap::new(),
                module_edges: Vec::new(),
                blast_reverse: Vec::new(),
            };
        }

        let (definers_by_name, callers_by_name) = index_definers_and_callers(&files);

        let mut mentioned_sorted: Vec<&str> =
            mentioned_symbols.iter().map(String::as_str).collect();
        mentioned_sorted.sort_unstable();
        mentioned_sorted.dedup();

        let mut edges: Vec<(usize, usize, f64)> = Vec::new();
        let mut graph = Self {
            files,
            csr: CsrGraph::default(),
            symbol_callers: HashMap::new(),
            module_edges: Vec::new(),
            blast_reverse: vec![Vec::new(); node_count],
        };

        // Sort symbol names for deterministic edge construction.
        let mut sym_names: Vec<&str> = definers_by_name.keys().copied().collect();
        sym_names.sort_unstable();

        for name in sym_names {
            let (Some(definers), Some(callers)) =
                (definers_by_name.get(name), callers_by_name.get(name))
            else {
                continue;
            };
            if callers.is_empty() {
                continue;
            }
            graph.record_symbol_edges(
                &mut edges,
                name,
                definers,
                callers,
                &mentioned_sorted,
                config,
            );
        }

        for callers in &mut graph.blast_reverse {
            callers.sort_unstable();
            callers.dedup();
        }
        graph.module_edges.sort_unstable();
        graph.module_edges.dedup();
        graph.csr = CsrGraph::from_edges(node_count, &edges);
        graph
    }

    fn record_symbol_edges(
        &mut self,
        edges: &mut Vec<(usize, usize, f64)>,
        name: &str,
        definers: &[(usize, bool)],
        callers: &[(usize, bool)],
        mentioned_sorted: &[&str],
        config: &MapConfig,
    ) {
        // Compute sqrt(num_refs) once per symbol outside the definer loop.
        let ref_scale = usize_to_f64(callers.len()).sqrt();
        let base_mult = symbol_base_multiplier(name, definers.len(), mentioned_sorted, config);
        let leading_private = name.starts_with('_');

        for &(def_idx, is_public) in definers {
            let Some(def_entry) = self.files.get(def_idx) else {
                continue;
            };
            let def_family = language_family(def_entry.lang.as_key());
            let def_mod = file_module_key(&def_entry.path);
            let is_private_sym = leading_private || !is_public;
            let sym_weight = if is_private_sym {
                ref_scale * base_mult * config.weights.private
            } else {
                ref_scale * base_mult
            };

            let mut distinct_callers = Vec::new();
            for &(caller_idx, is_explicit) in callers {
                if caller_idx == def_idx {
                    continue;
                }
                let Some(caller_entry) = self.files.get(caller_idx) else {
                    continue;
                };
                if language_family(caller_entry.lang.as_key()) != def_family {
                    continue;
                }
                let caller_mod = file_module_key(&caller_entry.path);
                let same_module = !caller_mod.is_empty() && caller_mod == def_mod;
                if is_private_sym && !same_module {
                    continue;
                }

                distinct_callers.push(caller_idx);
                let edge_weight = if is_explicit {
                    sym_weight * config.weights.explicit_edge
                } else {
                    sym_weight
                };
                edges.push((caller_idx, def_idx, edge_weight));
                if !caller_mod.is_empty() && !def_mod.is_empty() && caller_mod != def_mod {
                    self.module_edges.push((caller_mod, def_mod.clone()));
                }
                let precise_for_blast = is_explicit
                    || definers.len() == 1
                    || (same_module && definers.len() <= config.overdefined_max_definers);
                if precise_for_blast && let Some(rev) = self.blast_reverse.get_mut(def_idx) {
                    rev.push(caller_idx);
                }
            }
            if !distinct_callers.is_empty() {
                distinct_callers.sort_unstable();
                distinct_callers.dedup();
                self.symbol_callers
                    .insert((def_idx, name.to_owned()), distinct_callers);
            }
        }
    }

    /// Runs Personalized `PageRank` with optional focused file paths.
    #[must_use]
    pub fn rank_files(&self, config: &MapConfig, focus_paths: &[String]) -> Vec<RankedFile> {
        let n = self.files.len();
        if n == 0 {
            return Vec::new();
        }
        let mut focus_indices = Vec::new();
        for (idx, entry) in self.files.iter().enumerate() {
            if focus_paths
                .iter()
                .any(|f| f == &entry.path || entry.path.ends_with(f.as_str()))
            {
                focus_indices.push(idx);
            }
        }

        let scores = personalized_pagerank(&self.csr, &focus_indices, config);

        // Compute file-level incoming caller counts.
        let mut fan_in = vec![0usize; n];
        for src in 0..n {
            let (cols, _) = self.csr.neighbors(src);
            for &dst in cols {
                if let Some(slot) = fan_in.get_mut(dst) {
                    *slot += 1;
                }
            }
        }

        let mut ranked: Vec<RankedFile> = self
            .files
            .iter()
            .enumerate()
            .map(|(idx, entry)| RankedFile {
                rank: FileRank {
                    path: entry.path.clone(),
                    score: scores.get(idx).copied().unwrap_or(0.0),
                },
                fan_in: fan_in.get(idx).copied().unwrap_or(0),
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.rank
                .score
                .partial_cmp(&a.rank.score)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.rank.path.cmp(&b.rank.path))
        });
        ranked
    }

    /// Returns the number of distinct files calling `symbol_name` defined in
    /// `path`.
    #[must_use]
    pub fn caller_count_for(&self, path: &str, symbol_name: &str) -> usize {
        let Ok(file_idx) = self.files.binary_search_by(|e| e.path.as_str().cmp(path)) else {
            return 0;
        };
        self.symbol_callers
            .get(&(file_idx, symbol_name.to_owned()))
            .map_or(0, Vec::len)
    }

    /// Returns `true` when any prior edge exists from `from_mod` to `to_mod`.
    #[must_use]
    pub fn has_observed_module_edge(&self, from_mod: &str, to_mod: &str) -> bool {
        if from_mod == to_mod {
            return true;
        }
        self.module_edges
            .binary_search_by(|(a, b)| {
                a.as_str()
                    .cmp(from_mod)
                    .then_with(|| b.as_str().cmp(to_mod))
            })
            .is_ok()
    }

    /// Computes direct and transitive callers up to `max_depth` for a symbol in
    /// `target_path`.
    #[must_use]
    pub fn blast_radius(
        &self,
        target_path: &str,
        symbol_name: &str,
        max_depth: usize,
    ) -> BlastRadiusReport {
        let Ok(target_idx) = self
            .files
            .binary_search_by(|e| e.path.as_str().cmp(target_path))
        else {
            return BlastRadiusReport::default();
        };

        let initial_callers: Vec<usize> = self
            .symbol_callers
            .get(&(target_idx, symbol_name.to_owned()))
            .cloned()
            .unwrap_or_default();

        let mut visited = vec![false; self.files.len()];
        if let Some(slot) = visited.get_mut(target_idx) {
            *slot = true;
        }

        let mut direct_callers = Vec::new();
        let mut indirect_callers = Vec::new();
        let mut queue: VecDeque<(usize, usize)> = VecDeque::new();

        for caller_idx in initial_callers {
            if visited.get(caller_idx).copied().unwrap_or(true) {
                continue;
            }
            if let Some(slot) = visited.get_mut(caller_idx) {
                *slot = true;
            }
            if let Some(entry) = self.files.get(caller_idx) {
                direct_callers.push(entry.path.clone());
            }
            if max_depth > 1 {
                queue.push_back((caller_idx, 1));
            }
        }

        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            for &next_caller in self.blast_reverse.get(cur).map_or(&[][..], Vec::as_slice) {
                if visited.get(next_caller).copied().unwrap_or(true) {
                    continue;
                }
                if let Some(slot) = visited.get_mut(next_caller) {
                    *slot = true;
                }
                if let Some(entry) = self.files.get(next_caller) {
                    indirect_callers.push(entry.path.clone());
                }
                queue.push_back((next_caller, depth + 1));
            }
        }

        direct_callers.sort();
        indirect_callers.sort();

        let mut affected_modules: Vec<String> = direct_callers
            .iter()
            .chain(indirect_callers.iter())
            .map(|path| file_module_key(path))
            .filter(|m| !m.is_empty())
            .collect();
        affected_modules.sort();
        affected_modules.dedup();

        let test_files: Vec<String> = direct_callers
            .iter()
            .chain(indirect_callers.iter())
            .filter(|path| is_test_path(path))
            .cloned()
            .collect();

        BlastRadiusReport {
            direct_callers,
            indirect_callers,
            affected_modules,
            test_files,
        }
    }
}

/// Runs Personalized `PageRank` over a [`CsrGraph`].
#[must_use]
pub fn personalized_pagerank(
    graph: &CsrGraph,
    focus_indices: &[usize],
    config: &MapConfig,
) -> Vec<f64> {
    let n = graph.node_count;
    if n == 0 {
        return Vec::new();
    }

    let mut base = vec![1.0f64; n];
    for &idx in focus_indices {
        if let Some(slot) = base.get_mut(idx) {
            *slot += config.weights.focus;
        }
    }
    let base_sum: f64 = base.iter().sum();
    if base_sum > 0.0 {
        for slot in &mut base {
            *slot /= base_sum;
        }
    }

    let mut rank = base.clone();
    let mut next = vec![0.0f64; n];
    let damping = config.damping;
    let teleport = 1.0 - damping;

    for _ in 0..config.max_iters {
        for (slot, &b) in next.iter_mut().zip(base.iter()) {
            *slot = teleport * b;
        }

        let mut dangling_mass = 0.0f64;
        for src in 0..n {
            let r = rank.get(src).copied().unwrap_or(0.0);
            let out_sum = graph.out_weight_sums.get(src).copied().unwrap_or(0.0);
            if out_sum <= 0.0 {
                dangling_mass += r;
                continue;
            }
            let (cols, ws) = graph.neighbors(src);
            for (&dst, &w) in cols.iter().zip(ws.iter()) {
                if let Some(slot) = next.get_mut(dst) {
                    *slot = (damping * r).mul_add(w / out_sum, *slot);
                }
            }
        }

        if dangling_mass > 0.0 {
            for (slot, &b) in next.iter_mut().zip(base.iter()) {
                *slot = (damping * dangling_mass).mul_add(b, *slot);
            }
        }

        let delta: f64 = rank
            .iter()
            .zip(next.iter())
            .map(|(a, b)| (a - b).abs())
            .sum();
        rank.clone_from(&next);
        if delta < config.epsilon {
            break;
        }
    }

    rank
}

/// Derives a normalized crate or module key from a repository-relative path.
#[must_use]
pub fn file_module_key(path: &str) -> String {
    let trimmed = path.trim_start_matches("./");
    let mut parts = trimmed.split('/');
    let Some(first) = parts.next() else {
        return String::new();
    };
    let is_workspace_root = matches!(first, "crates" | "packages" | "apps" | "libs" | "services");
    parts.next().map_or_else(
        || first.to_owned(),
        |second| {
            if is_workspace_root || parts.next().is_some() {
                format!("{first}/{second}")
            } else {
                first.to_owned()
            }
        },
    )
}

/// Suggests the lowest shared non-cyclic module or crate that every module in
/// `participants` can already reach without introducing a dependency cycle.
#[must_use]
pub fn suggest_hoist_module(
    participants: &[String],
    module_edges: &[(String, String)],
) -> Option<String> {
    if participants.is_empty() {
        return None;
    }

    let mut all_modules: Vec<String> = participants.to_vec();
    for (a, b) in module_edges {
        all_modules.push(a.clone());
        all_modules.push(b.clone());
    }
    all_modules.sort();
    all_modules.dedup();

    // Candidate module M must be reachable from every participant (or equal to
    // it) and must NOT reach any participant other than itself (non-cyclic).
    let mut best: Option<(usize, String)> = None;
    for candidate in &all_modules {
        let reaches_other = participants
            .iter()
            .any(|p| p != candidate && module_reaches(candidate, p, module_edges));
        if reaches_other {
            continue;
        }
        let all_can_reach = participants
            .iter()
            .all(|p| p == candidate || module_reaches(p, candidate, module_edges));
        if all_can_reach {
            // Prefer the module with the fewest outgoing edges (lowest/leaf).
            let out_deg = module_edges.iter().filter(|(a, _)| a == candidate).count();
            let replace = best
                .as_ref()
                .is_none_or(|(best_deg, best_mod)| (out_deg, candidate) < (*best_deg, best_mod));
            if replace {
                best = Some((out_deg, candidate.clone()));
            }
        }
    }

    best.map(|(_, module)| module)
}

fn module_reaches(start: &str, goal: &str, edges: &[(String, String)]) -> bool {
    if start == goal {
        return true;
    }
    let mut visited: Vec<&str> = vec![start];
    let mut queue: VecDeque<&str> = VecDeque::from([start]);
    while let Some(cur) = queue.pop_front() {
        for (src, dst) in edges {
            if src == cur {
                if dst == goal {
                    return true;
                }
                if !visited.contains(&dst.as_str()) {
                    visited.push(dst.as_str());
                    queue.push_back(dst.as_str());
                }
            }
        }
    }
    false
}

/// Returns `true` when `path` is a unit or end-to-end test file.
#[must_use]
pub(crate) fn is_test_path(path: &str) -> bool {
    path.contains("/tests/")
        || path.starts_with("tests/")
        || path.ends_with("/tests.rs")
        || path.ends_with("_test.rs")
        || path.ends_with("_test.go")
        || path.ends_with(".test.ts")
        || path.ends_with(".spec.ts")
        || path.ends_with("Tests.swift")
}

fn is_compound_identifier(name: &str, min_len: usize) -> bool {
    name.len() >= min_len && split_identifier_stems(name).len() >= 2
}

type SymbolPostingMap<'a> = HashMap<&'a str, Vec<(usize, bool)>>;

fn index_definers_and_callers<'a>(
    files: &[&'a FileIndexEntry],
) -> (SymbolPostingMap<'a>, SymbolPostingMap<'a>) {
    let mut definers_by_name: SymbolPostingMap<'a> = HashMap::new();
    for (file_idx, entry) in files.iter().enumerate() {
        for sym in &entry.symbols {
            let slot = definers_by_name.entry(sym.name.as_str()).or_default();
            if let Some(existing) = slot.iter_mut().find(|(id, _)| *id == file_idx) {
                existing.1 |= sym.is_public;
            } else {
                slot.push((file_idx, sym.is_public));
            }
        }
    }

    let mut callers_by_name: SymbolPostingMap<'a> = HashMap::new();
    for (caller_idx, entry) in files.iter().enumerate() {
        for ident in &entry.references {
            // Skip self-declared names unless explicitly imported as a whole
            // segment from another module.
            let is_explicit_import = entry.imports.iter().any(|imp| {
                imp.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .any(|seg| seg == ident.as_str())
            });
            if !is_explicit_import && entry.symbols.iter().any(|sym| sym.name == *ident) {
                continue;
            }
            if definers_by_name.contains_key(ident.as_str()) {
                let is_explicit = entry.imports.iter().any(|imp| imp.contains(ident.as_str()))
                    || entry.supertypes.iter().any(|sup| sup == ident);
                callers_by_name
                    .entry(ident.as_str())
                    .or_default()
                    .push((caller_idx, is_explicit));
            }
        }
    }
    (definers_by_name, callers_by_name)
}

fn symbol_base_multiplier(
    name: &str,
    definer_count: usize,
    mentioned_sorted: &[&str],
    config: &MapConfig,
) -> f64 {
    let mut base_mult = 1.0f64;
    if mentioned_sorted.binary_search(&name).is_ok() {
        base_mult *= config.weights.mentioned;
    }
    if is_compound_identifier(name, config.compound_min_len) {
        base_mult *= config.weights.compound;
    }
    if definer_count > config.overdefined_max_definers {
        base_mult *= config.weights.overdefined;
    }
    base_mult
}

fn language_family(lang_key: &str) -> &str {
    match lang_key {
        "javascript" | "jsx" | "typescript" | "tsx" => "ecmascript",
        other => other,
    }
}

fn usize_to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}
