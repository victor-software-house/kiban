//! Dependency Structure Matrix (DSM) ordering and output formats.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Write as _,
};

use serde::{Deserialize, Serialize};

use crate::{
    contracts::pattern_matches,
    cycles::kosaraju_scc,
    graph::{ModuleGraph, ModuleRole},
};

/// Options for matrix depth and focus filters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DsmOptions {
    /// Directory depth (`0` means one row per file).
    pub depth: usize,
    /// Optional glob to keep matching modules and neighbors.
    pub focus: Option<String>,
    /// Keep only modules inside cycle blocks.
    pub cycles_only: bool,
}

impl Default for DsmOptions {
    fn default() -> Self {
        Self {
            depth: 2,
            focus: None,
            cycles_only: false,
        }
    }
}

/// Matrix rows, cycle tags, and edge counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DsmMatrix {
    /// Row and column labels in display order.
    pub labels: Vec<String>,
    /// Cycle block ID per row (`Some(id)` inside a cycle).
    pub cycle_blocks: Vec<Option<usize>>,
    /// Edge counts (`cells[row][col]`).
    pub cells: Vec<Vec<usize>>,
    /// Total edges shown.
    pub total_edges: usize,
}

/// Builds an ordered [`DsmMatrix`] from `graph`.
#[must_use]
pub fn build_dsm(graph: &ModuleGraph, opts: &DsmOptions) -> DsmMatrix {
    // Group internal non-test nodes by prefix at `opts.depth`.
    let mut group_ids: BTreeMap<String, usize> = BTreeMap::new();
    let mut group_labels: Vec<String> = Vec::new();
    let mut node_to_group: BTreeMap<usize, usize> = BTreeMap::new();

    for node in &graph.nodes {
        if node.role == ModuleRole::External || node.role == ModuleRole::Test {
            continue;
        }
        let label = group_label(&node.path, opts.depth);
        let gid = if let Some(&existing) = group_ids.get(&label) {
            existing
        } else {
            let next = group_labels.len();
            group_ids.insert(label.clone(), next);
            group_labels.push(label);
            next
        };
        node_to_group.insert(node.id, gid);
    }

    let g_count = group_labels.len();
    let mut edge_weights: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for edge in &graph.edges {
        if edge.is_dev {
            continue;
        }
        if let (Some(&src_g), Some(&dst_g)) =
            (node_to_group.get(&edge.from), node_to_group.get(&edge.to))
            && src_g != dst_g
        {
            *edge_weights.entry((src_g, dst_g)).or_insert(0) += 1;
        }
    }

    // Compute SCCs on group graph to cluster cycle blocks together.
    let mut adj = vec![Vec::new(); g_count];
    let mut rev = vec![Vec::new(); g_count];
    for &(u, v) in edge_weights.keys() {
        if let Some(list) = adj.get_mut(u) {
            list.push(v);
        }
        if let Some(list) = rev.get_mut(v) {
            list.push(u);
        }
    }
    let sccs = kosaraju_scc(g_count, &adj, &rev);
    let ordered_sccs = topo_order_sccs(&sccs, &adj);

    let mut ordered_groups = Vec::new();
    let mut group_cycle_block: BTreeMap<usize, Option<usize>> = BTreeMap::new();
    let mut next_cycle_id = 0usize;

    for comp in ordered_sccs {
        let block_id = (comp.len() >= 2).then(|| {
            let id = next_cycle_id;
            next_cycle_id += 1;
            id
        });
        for gid in comp {
            group_cycle_block.insert(gid, block_id);
            ordered_groups.push(gid);
        }
    }

    filter_dsm_groups(
        &mut ordered_groups,
        &group_labels,
        &group_cycle_block,
        &adj,
        &rev,
        opts,
    );

    let n = ordered_groups.len();
    let labels: Vec<String> = ordered_groups
        .iter()
        .filter_map(|&gid| group_labels.get(gid).cloned())
        .collect();
    let cycle_blocks: Vec<Option<usize>> = ordered_groups
        .iter()
        .map(|gid| group_cycle_block.get(gid).copied().flatten())
        .collect();

    let mut cells = vec![vec![0usize; n]; n];
    let mut total_edges = 0usize;
    for (r, &src_g) in ordered_groups.iter().enumerate() {
        for (c, &dst_g) in ordered_groups.iter().enumerate() {
            if let Some(&w) = edge_weights.get(&(src_g, dst_g)) {
                if let Some(cell) = cells.get_mut(r).and_then(|row| row.get_mut(c)) {
                    *cell = w;
                }
                total_edges += w;
            }
        }
    }

    DsmMatrix {
        labels,
        cycle_blocks,
        cells,
        total_edges,
    }
}

fn filter_dsm_groups(
    ordered_groups: &mut Vec<usize>,
    group_labels: &[String],
    group_cycle_block: &BTreeMap<usize, Option<usize>>,
    adj: &[Vec<usize>],
    rev: &[Vec<usize>],
    opts: &DsmOptions,
) {
    if opts.cycles_only {
        ordered_groups.retain(|gid| group_cycle_block.get(gid).copied().flatten().is_some());
    }
    if let Some(focus_glob) = &opts.focus {
        let mut keep = BTreeSet::new();
        for &gid in ordered_groups.iter() {
            if let Some(lbl) = group_labels.get(gid)
                && pattern_matches(focus_glob, lbl)
            {
                keep.insert(gid);
            }
        }
        let seeds: Vec<usize> = keep.iter().copied().collect();
        for gid in seeds {
            for &nxt in adj.get(gid).map_or(&[][..], Vec::as_slice) {
                keep.insert(nxt);
            }
            for &prev in rev.get(gid).map_or(&[][..], Vec::as_slice) {
                keep.insert(prev);
            }
        }
        ordered_groups.retain(|gid| keep.contains(gid));
    }
}

/// Formats a [`DsmMatrix`] as a plain ASCII grid.
#[must_use]
pub fn render_dsm_ascii(matrix: &DsmMatrix) -> String {
    if matrix.labels.is_empty() {
        return "DSM (empty)\n".to_owned();
    }
    let width = matrix
        .labels
        .iter()
        .map(String::len)
        .max()
        .unwrap_or(4)
        .max(4);
    let mut out = String::new();
    let _ = write!(out, "{:>width$} |", "mod");
    for idx in 0..matrix.labels.len() {
        let _ = write!(out, " {:>2}", idx + 1);
    }
    out.push('\n');
    let _ = write!(out, "{:-<width$}-+", "");
    for _ in 0..matrix.labels.len() {
        out.push_str("---");
    }
    out.push('\n');

    for (r, label) in matrix.labels.iter().enumerate() {
        let tag = matrix
            .cycle_blocks
            .get(r)
            .copied()
            .flatten()
            .map_or(" ", |_| "*");
        let _ = write!(out, "{label:>width$}{tag}|");
        if let Some(row) = matrix.cells.get(r) {
            for (c, &val) in row.iter().enumerate() {
                if r == c {
                    out.push_str("  .");
                } else if val == 0 {
                    out.push_str("   ");
                } else {
                    let _ = write!(out, " {val:>2}");
                }
            }
        }
        out.push('\n');
    }
    out
}

/// Formats a [`DsmMatrix`] as one offline HTML page.
#[must_use]
pub fn render_dsm_html(matrix: &DsmMatrix) -> String {
    let mut out = String::from(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>kiban DSM</title><style>body{font-family:monospace;padding:16px}table{border-collapse:collapse}th,td{border:1px solid #ccc;padding:4px 6px;text-align:center}td.diag{background:#eee}td.cycle{background:#fde2e2;font-weight:bold}td.dep{background:#e2f0fd}</style></head><body><h1>Dependency Structure Matrix</h1><table><thead><tr><th>Module</th>"#,
    );
    for (idx, label) in matrix.labels.iter().enumerate() {
        let _ = write!(
            out,
            r#"<th title="{}">{}</th>"#,
            html_escape(label),
            idx + 1
        );
    }
    out.push_str("</tr></thead><tbody>");
    for (r, label) in matrix.labels.iter().enumerate() {
        let row_cycle = matrix.cycle_blocks.get(r).copied().flatten();
        let _ = write!(
            out,
            r#"<tr><th style="text-align:left">{} ({})</th>"#,
            html_escape(label),
            r + 1
        );
        if let Some(row) = matrix.cells.get(r) {
            for (c, &val) in row.iter().enumerate() {
                let col_cycle = matrix.cycle_blocks.get(c).copied().flatten();
                match (r == c, val, row_cycle.is_some() && row_cycle == col_cycle) {
                    (true, _, _) => out.push_str(r#"<td class="diag">.</td>"#),
                    (false, 0, _) => out.push_str("<td></td>"),
                    (false, val, true) => {
                        let _ = write!(out, r#"<td class="cycle">{val}</td>"#);
                    }
                    (false, val, false) => {
                        let _ = write!(out, r#"<td class="dep">{val}</td>"#);
                    }
                }
            }
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table></body></html>\n");
    out
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn group_label(path: &str, depth: usize) -> String {
    if depth == 0 {
        return path.to_owned();
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .take(depth)
        .collect();
    parts.join("/")
}

fn topo_order_sccs(sccs: &[Vec<usize>], adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let c_count = sccs.len();
    let mut node_to_comp = BTreeMap::new();
    for (cid, comp) in sccs.iter().enumerate() {
        for &node in comp {
            node_to_comp.insert(node, cid);
        }
    }
    let mut dag_adj: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); c_count];
    let mut in_deg = vec![0usize; c_count];
    for (cid, comp) in sccs.iter().enumerate() {
        for &u in comp {
            for &v in adj.get(u).map_or(&[][..], Vec::as_slice) {
                if let Some(&target_cid) = node_to_comp.get(&v)
                    && target_cid != cid
                    && dag_adj
                        .get_mut(cid)
                        .is_some_and(|set| set.insert(target_cid))
                    && let Some(d) = in_deg.get_mut(target_cid)
                {
                    *d += 1;
                }
            }
        }
    }

    let mut queue = VecDeque::new();
    for (cid, &deg) in in_deg.iter().enumerate() {
        if deg == 0 {
            queue.push_back(cid);
        }
    }
    let mut order = Vec::with_capacity(c_count);
    while let Some(cid) = queue.pop_front() {
        order.push(cid);
        if let Some(nexts) = dag_adj.get(cid) {
            for &nxt in nexts {
                if let Some(d) = in_deg.get_mut(nxt) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        queue.push_back(nxt);
                    }
                }
            }
        }
    }
    order
        .into_iter()
        .filter_map(|cid| sccs.get(cid).cloned())
        .collect()
}
