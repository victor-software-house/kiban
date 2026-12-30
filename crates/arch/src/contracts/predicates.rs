//! Edge checks, glob cache, and graph reach helpers.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
};

use globset::{Glob, GlobMatcher};
use kiban_core::error::KibanError;
use regex::Regex;

use crate::{
    config::{IndependenceRule, LayerSpec, ProtectedRule},
    graph::ModuleGraph,
};

pub(super) fn layer_edge_violates(spec: &LayerSpec, src: &str, dst: &str) -> bool {
    // Rank 0 is highest layer; higher rank is lower foundation layer.
    // Lower layer (larger rank) must not import higher layer (smaller rank).
    matches!(
        (layer_rank(spec, src), layer_rank(spec, dst)),
        (Some(src_rank), Some(dst_rank)) if src_rank > dst_rank
    )
}

fn layer_rank(spec: &LayerSpec, path: &str) -> Option<usize> {
    let normalized = path.replace('\\', "/");
    for (rank, entry) in spec.layers.iter().enumerate() {
        for raw_group in entry.split('|') {
            let token = raw_group.trim().trim_start_matches(':');
            let full = match &spec.container {
                Some(container) if !container.is_empty() => {
                    format!("{}/{token}", container.trim_end_matches('/'))
                }
                Some(_) | None => token.to_owned(),
            };
            if pattern_matches(&full, &normalized)
                || normalized == full
                || normalized.starts_with(&format!("{full}/"))
                || normalized.contains(&format!("/{full}/"))
            {
                return Some(rank);
            }
        }
    }
    None
}

pub(super) fn compile_slice_regex(rule: &IndependenceRule) -> Result<Option<Regex>, KibanError> {
    rule.slice_pattern
        .as_deref()
        .map(|pat| {
            Regex::new(pat).map_err(|err| KibanError::invalid_pattern("slice_pattern", pat, err))
        })
        .transpose()
}

pub(super) fn independence_violates(
    rule: &IndependenceRule,
    slice_re: Option<&Regex>,
    src: &str,
    dst: &str,
) -> bool {
    if let Some(re) = slice_re {
        let src_slice = re
            .captures(src)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str());
        let dst_slice = re
            .captures(dst)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str());
        if let (Some(a), Some(b)) = (src_slice, dst_slice)
            && a != b
        {
            return true;
        }
    }
    let src_idx = rule
        .modules
        .iter()
        .position(|pat| pattern_matches(pat, src));
    let dst_idx = rule
        .modules
        .iter()
        .position(|pat| pattern_matches(pat, dst));
    matches!((src_idx, dst_idx), (Some(a), Some(b)) if a != b)
}

pub(crate) fn protected_violates(rule: &ProtectedRule, src: &str, dst: &str) -> bool {
    let root_dir = format!("{}/", rule.root.trim_end_matches('/'));
    let is_inside = |path: &str| {
        pattern_matches(&rule.root, path) || path == rule.root || path.starts_with(&root_dir)
    };
    is_inside(dst) && !is_inside(src) && !matches_any_pattern(&rule.facade, dst)
}

pub(super) fn build_prod_adj(graph: &ModuleGraph) -> Vec<Vec<usize>> {
    let mut adj = vec![Vec::new(); graph.nodes.len()];
    for edge in &graph.edges {
        if !edge.is_dev
            && let Some(row) = adj.get_mut(edge.from)
        {
            row.push(edge.to);
        }
    }
    adj
}

pub(super) fn reachable_prod_nodes(prod_adj: &[Vec<usize>], start: usize) -> BTreeSet<usize> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    if let Some(first_hops) = prod_adj.get(start) {
        for &nxt in first_hops {
            if visited.insert(nxt) {
                queue.push_back(nxt);
            }
        }
    }
    while let Some(cur) = queue.pop_front() {
        if let Some(neighbors) = prod_adj.get(cur) {
            for &nxt in neighbors {
                if visited.insert(nxt) {
                    queue.push_back(nxt);
                }
            }
        }
    }
    visited
}

pub(super) fn matches_waiver(waivers: &[(String, String)], src: &str, dst: &str) -> Option<usize> {
    waivers
        .iter()
        .position(|(w_src, w_dst)| pattern_matches(w_src, src) && pattern_matches(w_dst, dst))
}

pub(crate) fn matches_any_pattern(patterns: &[String], text: &str) -> bool {
    patterns.iter().any(|pat| pattern_matches(pat, text))
}

thread_local! {
    static GLOB_CACHE: RefCell<BTreeMap<String, Option<GlobMatcher>>> =
        const { RefCell::new(BTreeMap::new()) };
}

pub(crate) fn pattern_matches(pattern: &str, text: &str) -> bool {
    if pattern == text {
        return true;
    }
    let glob_hit = GLOB_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if !map.contains_key(pattern) {
            let compiled = Glob::new(pattern).ok().map(|g| g.compile_matcher());
            map.insert(pattern.to_owned(), compiled);
        }
        map.get(pattern)
            .and_then(Option::as_ref)
            .is_some_and(|matcher| matcher.is_match(text))
    });
    glob_hit || {
        let trimmed = pattern.trim_end_matches('/');
        !trimmed.is_empty() && text.starts_with(&format!("{trimmed}/"))
    }
}
