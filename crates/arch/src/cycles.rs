//! Cycle checks, cycle breakers, and Cargo `[features]` loop checks.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation},
    plan::Severity,
};
use serde::{Deserialize, Serialize};
use toml::Value as TomlValue;

use crate::{
    config::{ArchConfig, CargoFeatureConfig},
    graph::ModuleGraph,
    line_span,
};

/// One strongly connected cycle component and its nominated breaker edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CycleReport {
    /// Node IDs in the strongly connected component (sorted).
    pub members: Vec<usize>,
    /// Module paths in the component.
    pub member_paths: Vec<String>,
    /// Minimum-cut edges nominated to break the cycle.
    pub breaker_edges: Vec<(String, String)>,
}

/// Finds strongly connected components (SCCs) with an iterative Kosaraju pass.
///
/// Uses explicit stacks so deep graphs never overflow the call stack.
#[must_use]
pub fn kosaraju_scc(
    node_count: usize,
    adj: &[Vec<usize>],
    rev_adj: &[Vec<usize>],
) -> Vec<Vec<usize>> {
    let mut visited = vec![false; node_count];
    let mut finish_order = Vec::with_capacity(node_count);

    // Pass 1: iterative post-order depth-first search (DFS) on forward graph.
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for start in 0..node_count {
        if visited.get(start).copied().unwrap_or(true) {
            continue;
        }
        if let Some(v) = visited.get_mut(start) {
            *v = true;
        }
        stack.push((start, 0));
        while let Some((node, next_idx)) = stack.last_mut() {
            let cur = *node;
            let neighbors = adj.get(cur).map_or(&[][..], Vec::as_slice);
            if *next_idx < neighbors.len() {
                let target = neighbors.get(*next_idx).copied().unwrap_or(0);
                *next_idx += 1;
                if !visited.get(target).copied().unwrap_or(true) {
                    if let Some(v) = visited.get_mut(target) {
                        *v = true;
                    }
                    stack.push((target, 0));
                }
            } else {
                finish_order.push(cur);
                let _ = stack.pop();
            }
        }
    }

    // Pass 2: iterative depth-first search on reversed graph.
    visited.fill(false);
    let mut components = Vec::new();
    let mut rev_stack: Vec<usize> = Vec::new();

    for &start in finish_order.iter().rev() {
        if visited.get(start).copied().unwrap_or(true) {
            continue;
        }
        let mut comp = Vec::new();
        if let Some(v) = visited.get_mut(start) {
            *v = true;
        }
        rev_stack.push(start);
        while let Some(cur) = rev_stack.pop() {
            comp.push(cur);
            for &prev in rev_adj.get(cur).map_or(&[][..], Vec::as_slice) {
                if !visited.get(prev).copied().unwrap_or(true) {
                    if let Some(v) = visited.get_mut(prev) {
                        *v = true;
                    }
                    rev_stack.push(prev);
                }
            }
        }
        comp.sort_unstable();
        components.push(comp);
    }

    components
}

/// Detects module cycles in `graph` and nominates minimum-cut breaker edges.
#[must_use]
pub fn detect_module_cycles(graph: &ModuleGraph, config: &ArchConfig) -> Vec<CycleReport> {
    if !config.detect_cycles || graph.nodes.is_empty() {
        return Vec::new();
    }

    let n = graph.nodes.len();
    let mut adj = vec![Vec::new(); n];
    let mut rev = vec![Vec::new(); n];
    let mut edge_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();

    for edge in &graph.edges {
        if edge.is_dev || edge.raw_specifier.starts_with("mod::") {
            continue;
        }
        if let Some(list) = adj.get_mut(edge.from) {
            list.push(edge.to);
        }
        if let Some(list) = rev.get_mut(edge.to) {
            list.push(edge.from);
        }
        *edge_counts.entry((edge.from, edge.to)).or_insert(0) += 1;
    }

    let sccs = kosaraju_scc(n, &adj, &rev);
    let mut reports = Vec::new();

    for comp in sccs {
        let is_self_loop = comp.len() == 1
            && comp
                .first()
                .is_some_and(|&id| adj.get(id).is_some_and(|ns| ns.contains(&id)));
        if comp.len() < 2 && !is_self_loop {
            continue;
        }
        let comp_set: BTreeSet<usize> = comp.iter().copied().collect();
        let breakers = nominate_cycle_breakers(&comp, &comp_set, graph, &edge_counts, config);
        let member_paths = comp
            .iter()
            .filter_map(|&id| graph.nodes.get(id).map(|node| node.path.clone()))
            .collect();
        reports.push(CycleReport {
            members: comp,
            member_paths,
            breaker_edges: breakers,
        });
    }

    reports
}

fn nominate_cycle_breakers(
    comp: &[usize],
    comp_set: &BTreeSet<usize>,
    graph: &ModuleGraph,
    edge_counts: &BTreeMap<(usize, usize), usize>,
    config: &ArchConfig,
) -> Vec<(String, String)> {
    // Score each internal directed pair `(u, v)` once using the filtered
    // component edge set (already excluding `mod::` and dev edges).
    let internal_pairs: Vec<((usize, usize), usize)> = edge_counts
        .iter()
        .filter(|&(&(u, v), _)| comp_set.contains(&u) && comp_set.contains(&v))
        .map(|(&pair, &cnt)| (pair, cnt))
        .collect();
    let comp_pairs: Vec<(usize, usize)> = internal_pairs.iter().map(|&(pair, _)| pair).collect();

    let mut scored: Vec<(f64, (usize, usize))> = internal_pairs
        .iter()
        .map(|&(pair, cnt)| (breaker_cost(pair, cnt, comp, &comp_pairs, config), pair))
        .collect();
    scored.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    // Pick a small cut of edges that breaks every cycle in the component,
    // then prune any earlier pick that became redundant.
    let mut removed: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut pick_order: Vec<(usize, usize)> = Vec::new();
    for (_, pair) in scored {
        if !scc_still_cyclic(comp, &comp_pairs, &removed) {
            break;
        }
        if removed.insert(pair) {
            pick_order.push(pair);
        }
    }
    for pair in &pick_order {
        removed.remove(pair);
        if scc_still_cyclic(comp, &comp_pairs, &removed) {
            removed.insert(*pair);
        }
    }
    pick_order
        .into_iter()
        .filter(|pair| removed.contains(pair))
        .filter_map(|(from, to)| {
            let src = graph.nodes.get(from)?;
            let dst = graph.nodes.get(to)?;
            Some((src.path.clone(), dst.path.clone()))
        })
        .collect()
}

fn breaker_cost(
    pair: (usize, usize),
    edge_count: usize,
    comp: &[usize],
    comp_pairs: &[(usize, usize)],
    config: &ArchConfig,
) -> f64 {
    let base = f64::from(u32::try_from(edge_count).unwrap_or(u32::MAX));
    let out_from_src = comp_pairs
        .iter()
        .filter(|&&(u, _)| u == pair.0)
        .count()
        .max(1);
    let out_factor = f64::from(u32::try_from(out_from_src).unwrap_or(1));
    let mut cost = base * out_factor;
    if is_single_cut_breaker(comp, pair, comp_pairs) {
        cost /= config.layer_breaker_weight.max(1.0);
    }
    cost
}

fn is_single_cut_breaker(
    comp: &[usize],
    candidate: (usize, usize),
    comp_pairs: &[(usize, usize)],
) -> bool {
    let mut removed = BTreeSet::new();
    removed.insert(candidate);
    !scc_still_cyclic(comp, comp_pairs, &removed)
}

fn scc_still_cyclic(
    comp: &[usize],
    all_pairs: &[(usize, usize)],
    removed: &BTreeSet<(usize, usize)>,
) -> bool {
    let mut local_id = BTreeMap::new();
    for (idx, &global) in comp.iter().enumerate() {
        local_id.insert(global, idx);
    }
    let n = comp.len();
    let mut adj = vec![Vec::new(); n];
    let mut rev = vec![Vec::new(); n];
    for &(u, v) in all_pairs {
        if removed.contains(&(u, v)) {
            continue;
        }
        if let (Some(&lu), Some(&lv)) = (local_id.get(&u), local_id.get(&v)) {
            if let Some(list) = adj.get_mut(lu) {
                list.push(lv);
            }
            if let Some(list) = rev.get_mut(lv) {
                list.push(lu);
            }
        }
    }
    let sub_sccs = kosaraju_scc(n, &adj, &rev);
    sub_sccs.iter().any(|c| {
        c.len() >= 2
            || (c.len() == 1
                && c.first()
                    .is_some_and(|&i| adj.get(i).is_some_and(|ns| ns.contains(&i))))
    })
}

/// Converts [`CycleReport`] findings into [`Diagnostic`] items.
#[must_use]
pub fn cycle_diagnostics(reports: &[CycleReport], severity: Severity) -> Vec<Diagnostic> {
    if severity == Severity::Off {
        return Vec::new();
    }
    let mut diags = Vec::with_capacity(reports.len());
    for report in reports {
        let primary = report.breaker_edges.first().map_or_else(
            || report.member_paths.first().cloned().unwrap_or_default(),
            |(src, _)| src.clone(),
        );
        let breakers_text = report
            .breaker_edges
            .iter()
            .map(|(a, b)| format!("{a} -> {b}"))
            .collect::<Vec<_>>()
            .join(", ");
        let related: Vec<RelatedLocation> = report
            .member_paths
            .iter()
            .skip(1)
            .map(|path| RelatedLocation {
                path: path.clone(),
                span: line_span(1),
                message: "cycle member".to_owned(),
            })
            .collect();
        diags.push(Diagnostic {
            rule_id: "arch/cycle".to_owned(),
            severity,
            path: primary,
            span: line_span(1),
            message: format!(
                "module dependency cycle ({} members): {}",
                report.member_paths.len(),
                report.member_paths.join(" -> ")
            ),
            note: Some(format!("minimum-cut breaker edge(s): {breakers_text}")),
            fix: None,
            related,
            rich_message: None,
            rich_note: None,
        });
    }
    diags
}

/// Checks `Cargo.toml` files for `[features]` loops and prod test features.
#[must_use]
pub fn check_cargo_features(repo_root: &Path, config: &CargoFeatureConfig) -> Vec<Diagnostic> {
    let manifests = if config.severity == Severity::Off {
        Vec::new()
    } else {
        collect_workspace_manifests(repo_root)
    };
    if manifests.is_empty() {
        return Vec::new();
    }

    let mut diags = Vec::new();
    let test_globs = build_globset(&config.test_feature_patterns);
    for (rel_path, parsed) in &manifests {
        collect_prod_test_feature_diags(rel_path, parsed, &test_globs, config.severity, &mut diags);
    }

    if config.detect_cycles {
        collect_feature_cycle_diags(&manifests, config.severity, &mut diags);
    }
    diags
}

fn collect_prod_test_feature_diags(
    rel_path: &str,
    parsed: &TomlValue,
    test_globs: &GlobSet,
    severity: Severity,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(pkg_name) = parsed
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(TomlValue::as_str)
    else {
        return;
    };
    for section in ["dependencies", "build-dependencies"] {
        let Some(deps) = parsed.get(section).and_then(TomlValue::as_table) else {
            continue;
        };
        for (dep_name, spec) in deps {
            let Some(feats) = spec.get("features").and_then(TomlValue::as_array) else {
                continue;
            };
            for f in feats {
                let Some(feat_str) = f.as_str() else {
                    continue;
                };
                if test_globs.is_match(feat_str) {
                    diags.push(Diagnostic { rule_id: "arch/cargo-test-feature".to_owned(),
                    severity,
                    path: rel_path.to_owned(),
                    span: line_span(1),
                    message: format!(
                        "prod crate {pkg_name:?} enables test feature {feat_str:?} on {dep_name:?}"
                    ),
                    note: Some(
                        "move this feature to [dev-dependencies] or adjust test_feature_patterns"
                            .to_owned(),
                    ),
                    fix: None,
                    related: Vec::new(), rich_message: None, rich_note: None });
                }
            }
        }
    }
}

fn collect_feature_cycle_diags(
    manifests: &[(String, TomlValue)],
    severity: Severity,
    diags: &mut Vec<Diagnostic>,
) {
    let mut feat_ids: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut feat_labels: Vec<(String, String, String)> = Vec::new();
    let mut edges: Vec<(usize, usize)> = Vec::new();

    let mut intern = |crate_name: &str, feat: &str, manifest_rel: &str| -> usize {
        let key = (crate_name.to_owned(), feat.to_owned());
        if let Some(&id) = feat_ids.get(&key) {
            return id;
        }
        let id = feat_labels.len();
        feat_ids.insert(key, id);
        feat_labels.push((
            crate_name.to_owned(),
            feat.to_owned(),
            manifest_rel.to_owned(),
        ));
        id
    };

    for (rel_path, parsed) in manifests {
        let Some(pkg_name) = parsed
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(TomlValue::as_str)
        else {
            continue;
        };
        let Some(features) = parsed.get("features").and_then(TomlValue::as_table) else {
            continue;
        };
        for (feat_name, raw_list) in features {
            let src_id = intern(pkg_name, feat_name, rel_path);
            let Some(entries) = raw_list.as_array() else {
                continue;
            };
            for entry in entries {
                let Some(spec) = entry.as_str() else {
                    continue;
                };
                let cleaned = spec.strip_prefix("dep:").unwrap_or(spec);
                if let Some((dep_raw, dep_feat)) = cleaned.split_once('/') {
                    let dep_crate = dep_raw.trim_end_matches('?');
                    let dst_id = intern(dep_crate, dep_feat, rel_path);
                    edges.push((src_id, dst_id));
                } else if features.contains_key(cleaned) {
                    let dst_id = intern(pkg_name, cleaned, rel_path);
                    edges.push((src_id, dst_id));
                }
            }
        }
    }

    if feat_labels.is_empty() {
        return;
    }
    let n = feat_labels.len();
    let mut adj = vec![Vec::new(); n];
    let mut rev = vec![Vec::new(); n];
    for &(u, v) in &edges {
        if let Some(list) = adj.get_mut(u) {
            list.push(v);
        }
        if let Some(list) = rev.get_mut(v) {
            list.push(u);
        }
    }
    for comp in kosaraju_scc(n, &adj, &rev) {
        let self_loop = comp.len() == 1
            && comp
                .first()
                .is_some_and(|&id| adj.get(id).is_some_and(|ns| ns.contains(&id)));
        if comp.len() < 2 && !self_loop {
            continue;
        }
        let names: Vec<String> = comp
            .iter()
            .filter_map(|&id| feat_labels.get(id).map(|(c, f, _)| format!("{c}/{f}")))
            .collect();
        let manifest_path = comp
            .first()
            .and_then(|&id| feat_labels.get(id).map(|(_, _, p)| p.clone()))
            .unwrap_or_else(|| "Cargo.toml".to_owned());
        diags.push(Diagnostic {
            rule_id: "arch/cargo-feature-cycle".to_owned(),
            severity,
            path: manifest_path,
            span: line_span(1),
            message: format!("transitive Cargo [features] cycle: {}", names.join(" -> ")),
            note: Some("break the feature activation loop across crates".to_owned()),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

fn collect_workspace_manifests(repo_root: &Path) -> Vec<(String, TomlValue)> {
    let mut out = Vec::new();
    let Some(root_val) = fs::read_to_string(repo_root.join("Cargo.toml"))
        .ok()
        .and_then(|text| toml::from_str::<TomlValue>(&text).ok())
    else {
        return out;
    };
    out.push(("Cargo.toml".to_owned(), root_val.clone()));
    if let Some(members) = root_val
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(TomlValue::as_array)
    {
        for member in members {
            let Some(rel) = member.as_str() else {
                continue;
            };
            let rel_manifest = format!("{}/Cargo.toml", rel.trim_end_matches('/'));
            let Ok(text) = fs::read_to_string(repo_root.join(&rel_manifest)) else {
                continue;
            };
            if let Ok(parsed) = toml::from_str::<TomlValue>(&text) {
                out.push((rel_manifest, parsed));
            }
        }
    }
    out
}

fn build_globset(patterns: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        if let Ok(glob) = Glob::new(pat) {
            builder.add(glob);
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}
