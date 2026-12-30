//! Edge and sparse graph build helpers for [`super::ModuleGraph`].

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_index::FileIndexEntry;
use kiban_syntax::{Parser, lang::Language};

use super::{
    ModuleEdge, ModuleNode, ModuleRole, RawImport,
    resolve::{CrateMeta, expand_rust_group_specifiers, resolve_or_create_target},
};

pub(super) enum SourceStore<'a> {
    Disk(&'a Path),
    Overlay {
        root: &'a Path,
        overrides: &'a BTreeMap<String, String>,
    },
    Memory(&'a BTreeMap<String, String>),
}

impl SourceStore<'_> {
    pub(super) fn read_to_string(&self, rel: &str) -> Option<String> {
        match self {
            Self::Disk(root) => fs::read_to_string(root.join(rel)).ok(),
            Self::Overlay { root, overrides } => overrides
                .get(rel)
                .cloned()
                .or_else(|| fs::read_to_string(root.join(rel)).ok()),
            Self::Memory(map) => map.get(rel).cloned(),
        }
    }
}

pub(super) fn resolve_direct_edges(
    raw_by_id: &[Vec<RawImport>],
    crate_owners: &[CrateMeta],
    dir_index: &BTreeMap<String, usize>,
    nodes: &mut Vec<ModuleNode>,
    path_to_id: &mut BTreeMap<String, usize>,
) -> (Vec<ModuleEdge>, BTreeMap<usize, Vec<usize>>) {
    let mut edges = Vec::new();
    let mut barrel_targets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();

    for (src_id, raws) in raw_by_id.iter().enumerate() {
        let Some(src_node) = nodes.get(src_id).cloned() else {
            continue;
        };
        let is_dev = src_node.role == ModuleRole::Test;
        for raw in raws {
            if raw.is_dynamic {
                continue;
            }
            for expanded in expand_rust_group_specifiers(&raw.specifier) {
                let Some(target_id) = resolve_or_create_target(
                    &src_node,
                    &expanded,
                    crate_owners,
                    dir_index,
                    nodes,
                    path_to_id,
                ) else {
                    continue;
                };
                if target_id == src_id {
                    continue;
                }
                if raw.is_barrel_reexport {
                    barrel_targets.entry(src_id).or_default().push(target_id);
                }
                edges.push(ModuleEdge {
                    from: src_id,
                    to: target_id,
                    raw_specifier: expanded,
                    line: raw.line,
                    is_indirect: false,
                    is_dev,
                });
            }
        }
    }
    (edges, barrel_targets)
}

pub(super) fn expand_barrel_reexports(
    barrel_targets: &BTreeMap<usize, Vec<usize>>,
    edges: &mut Vec<ModuleEdge>,
) {
    let direct_len = edges.len();
    let mut indirect_edges = Vec::new();
    for edge in edges.get(..direct_len).unwrap_or(&[]) {
        if !barrel_targets.contains_key(&edge.to) {
            continue;
        }
        let mut visited = BTreeSet::new();
        let mut stack = vec![edge.to];
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur) {
                continue;
            }
            if let Some(nexts) = barrel_targets.get(&cur) {
                for &nxt in nexts {
                    if nxt != edge.from && nxt != edge.to {
                        indirect_edges.push(ModuleEdge {
                            to: nxt,
                            is_indirect: true,
                            ..edge.clone()
                        });
                    }
                    if !visited.contains(&nxt) {
                        stack.push(nxt);
                    }
                }
            }
        }
    }
    edges.extend(indirect_edges);
}

pub(super) fn sort_and_dedup_edges(edges: &mut Vec<ModuleEdge>) {
    edges.sort_by(|a, b| {
        a.from
            .cmp(&b.from)
            .then_with(|| a.to.cmp(&b.to))
            .then_with(|| a.is_indirect.cmp(&b.is_indirect))
            .then_with(|| a.line.cmp(&b.line))
    });
    edges.dedup_by(|a, b| a.from == b.from && a.to == b.to && a.is_indirect == b.is_indirect);
}

pub(super) fn build_csr(
    node_count: usize,
    edges: &[ModuleEdge],
) -> (Vec<usize>, Vec<usize>, Vec<usize>, Vec<usize>) {
    let mut out_deg = vec![0usize; node_count];
    let mut in_deg = vec![0usize; node_count];
    for edge in edges {
        if let Some(d) = out_deg.get_mut(edge.from) {
            *d += 1;
        }
        if let Some(d) = in_deg.get_mut(edge.to) {
            *d += 1;
        }
    }

    let mut row_offsets = Vec::with_capacity(node_count + 1);
    let mut rev_row_offsets = Vec::with_capacity(node_count + 1);
    let mut acc = 0usize;
    let mut rev_acc = 0usize;
    row_offsets.push(0);
    rev_row_offsets.push(0);
    for idx in 0..node_count {
        acc += out_deg.get(idx).copied().unwrap_or(0);
        rev_acc += in_deg.get(idx).copied().unwrap_or(0);
        row_offsets.push(acc);
        rev_row_offsets.push(rev_acc);
    }

    let mut col_targets = vec![0usize; acc];
    let mut rev_col_sources = vec![0usize; rev_acc];
    let mut out_pos = row_offsets.clone();
    let mut in_pos = rev_row_offsets.clone();

    for edge in edges {
        if let Some(pos) = out_pos.get_mut(edge.from) {
            if let Some(slot) = col_targets.get_mut(*pos) {
                *slot = edge.to;
            }
            *pos += 1;
        }
        if let Some(pos) = in_pos.get_mut(edge.to) {
            if let Some(slot) = rev_col_sources.get_mut(*pos) {
                *slot = edge.from;
            }
            *pos += 1;
        }
    }

    (row_offsets, col_targets, rev_row_offsets, rev_col_sources)
}

pub(super) fn classify_role(path: &str, entry: &FileIndexEntry) -> ModuleRole {
    let lower = path.to_ascii_lowercase();
    if lower.contains("/tests/")
        || lower.starts_with("tests/")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.go")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".spec.ts")
        || lower.ends_with("/tests.rs")
    {
        return ModuleRole::Test;
    }
    if entry.symbols.iter().any(|sym| sym.is_public)
        || path.ends_with("/lib.rs")
        || path.ends_with("/mod.rs")
        || path.ends_with("/index.ts")
        || path.ends_with("/index.tsx")
    {
        ModuleRole::Public
    } else {
        ModuleRole::Internal
    }
}

pub(super) fn check_source_parse_health(bytes: &[u8], lang: Language) -> bool {
    let mut parser = Parser::new();
    lang.try_grammar()
        .filter(|grammar| parser.set_language(grammar).is_ok())
        .is_none_or(|_| {
            parser
                .parse(bytes, None)
                .is_some_and(|tree| !tree.root_node().has_error())
        })
}
