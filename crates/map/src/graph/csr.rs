//! Compressed sparse row (CSR) graph, `PageRank`, and hoist helpers.

use std::collections::VecDeque;

use crate::config::MapConfig;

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
