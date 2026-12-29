//! Plane A boundary rules, policy examples, waivers, and coupling metrics.

mod examples;
pub mod extract_guard;
#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
};

use globset::{Glob, GlobMatcher};
use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation},
    error::KibanError,
    plan::Severity,
};
use regex::Regex;

pub use self::{
    examples::validate_policy_examples,
    extract_guard::{BoundaryCheckResult, simulate_extract_boundaries},
};
use crate::{
    config::{ArchConfig, ForbiddenRule, IndependenceRule, LayerSpec, ProtectedRule},
    graph::{ModuleEdge, ModuleGraph, ModuleNode, ModuleRole},
    line_span,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum EvidenceState {
    Complete,
    Incomplete,
}

/// Runs all Plane A rules, waivers, fan caps, and package checks on `graph`.
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when a rule pattern or example is invalid.
pub fn evaluate_contracts(
    graph: &ModuleGraph,
    config: &ArchConfig,
) -> Result<(Vec<Diagnostic>, Vec<String>), KibanError> {
    validate_policy_examples(config)?;

    let mut diags = Vec::new();
    let mut degraded_checks = Vec::new();
    let evidence_state = if graph.evidence.parse_errors.is_empty()
        && graph.evidence.unresolved_dynamic_imports.is_empty()
    {
        EvidenceState::Complete
    } else {
        EvidenceState::Incomplete
    };

    evaluate_layers(
        graph,
        config,
        &mut diags,
        evidence_state,
        &mut degraded_checks,
    );
    evaluate_forbidden(
        graph,
        config,
        &mut diags,
        evidence_state,
        &mut degraded_checks,
    );
    evaluate_independence(
        graph,
        config,
        &mut diags,
        evidence_state,
        &mut degraded_checks,
    )?;
    evaluate_protected(
        graph,
        config,
        &mut diags,
        evidence_state,
        &mut degraded_checks,
    );
    evaluate_required(
        graph,
        config,
        &mut diags,
        evidence_state,
        &mut degraded_checks,
    );
    evaluate_coupling_and_sdp(graph, config, &mut diags);

    if config.flag_disjoint_packages {
        if evidence_state == EvidenceState::Incomplete {
            degraded_checks.push("arch/disjoint-packages".to_owned());
        }
        evaluate_disjoint_packages(graph, &mut diags);
    }

    degraded_checks.sort();
    degraded_checks.dedup();
    Ok((diags, degraded_checks))
}

fn evaluate_layers(
    graph: &ModuleGraph,
    config: &ArchConfig,
    diags: &mut Vec<Diagnostic>,
    evidence: EvidenceState,
    degraded: &mut Vec<String>,
) {
    for spec in &config.layers {
        if spec.severity == Severity::Off {
            continue;
        }
        let mut used_waivers = BTreeSet::new();
        for edge in &graph.edges {
            if edge.is_dev {
                continue;
            }
            let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
            else {
                continue;
            };
            if src.role == ModuleRole::External || dst.role == ModuleRole::External {
                continue;
            }
            if !layer_edge_violates(spec, &src.path, &dst.path) {
                continue;
            }
            if let Some(w_idx) = matches_waiver(&spec.ignore_imports, &src.path, &dst.path) {
                used_waivers.insert(w_idx);
                continue;
            }
            diags.push(edge_diag(
                "arch/layer",
                spec.severity,
                src,
                dst,
                edge,
                format!(
                    "layer contract {:?} forbids {} importing {}",
                    spec.name, src.path, dst.path
                ),
                spec.because.as_deref(),
            ));
        }
        emit_stale_waivers(
            &spec.name,
            &spec.ignore_imports,
            &used_waivers,
            config.on_stale_waiver,
            evidence,
            degraded,
            diags,
        );
    }
}

fn evaluate_forbidden(
    graph: &ModuleGraph,
    config: &ArchConfig,
    diags: &mut Vec<Diagnostic>,
    evidence: EvidenceState,
    degraded: &mut Vec<String>,
) {
    let has_transitive_rule = config
        .forbidden
        .iter()
        .any(|rule| rule.severity != Severity::Off && !rule.allow_indirect_imports);
    let direct_pairs: BTreeSet<(usize, usize)> = if has_transitive_rule {
        graph.edges.iter().map(|e| (e.from, e.to)).collect()
    } else {
        BTreeSet::new()
    };
    let prod_adj = if has_transitive_rule { build_prod_adj(graph) } else { Vec::new() };
    let mut reach_cache: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();

    for rule in &config.forbidden {
        if rule.severity == Severity::Off {
            continue;
        }
        let mut used_waivers = BTreeSet::new();
        for edge in &graph.edges {
            if edge.is_dev || (rule.allow_indirect_imports && edge.is_indirect) {
                continue;
            }
            let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
            else {
                continue;
            };
            if !(matches_any_pattern(&rule.from, &src.path)
                && matches_any_pattern(&rule.to, &dst.path))
            {
                continue;
            }
            if let Some(w_idx) = matches_waiver(&rule.ignore_imports, &src.path, &dst.path) {
                used_waivers.insert(w_idx);
                continue;
            }
            diags.push(edge_diag(
                "arch/forbidden",
                rule.severity,
                src,
                dst,
                edge,
                format!(
                    "forbidden contract {:?} blocks {} importing {}",
                    rule.name, src.path, dst.path
                ),
                rule.because.as_deref(),
            ));
        }

        // Check transitive paths when indirect imports are forbidden.
        if !rule.allow_indirect_imports {
            evaluate_forbidden_transitive(
                graph,
                rule,
                &direct_pairs,
                &prod_adj,
                &mut reach_cache,
                &mut used_waivers,
                diags,
            );
        }

        emit_stale_waivers(
            &rule.name,
            &rule.ignore_imports,
            &used_waivers,
            config.on_stale_waiver,
            evidence,
            degraded,
            diags,
        );
    }
}

fn evaluate_forbidden_transitive(
    graph: &ModuleGraph,
    rule: &ForbiddenRule,
    direct_pairs: &BTreeSet<(usize, usize)>,
    prod_adj: &[Vec<usize>],
    reach_cache: &mut BTreeMap<usize, BTreeSet<usize>>,
    used_waivers: &mut BTreeSet<usize>,
    diags: &mut Vec<Diagnostic>,
) {
    for src in &graph.nodes {
        if src.role == ModuleRole::External
            || src.role == ModuleRole::Test
            || !matches_any_pattern(&rule.from, &src.path)
        {
            continue;
        }
        let reachable = reach_cache
            .entry(src.id)
            .or_insert_with(|| reachable_prod_nodes(prod_adj, src.id));
        for &dst_id in reachable.iter() {
            if direct_pairs.contains(&(src.id, dst_id)) {
                continue;
            }
            let Some(dst) = graph.nodes.get(dst_id) else {
                continue;
            };
            if !matches_any_pattern(&rule.to, &dst.path) {
                continue;
            }
            if let Some(w_idx) = matches_waiver(&rule.ignore_imports, &src.path, &dst.path) {
                used_waivers.insert(w_idx);
                continue;
            }
            diags.push(
                Diagnostic::builder()
                    .rule_id("arch/forbidden")
                    .severity(rule.severity)
                    .path(src.path.as_str())
                    .span(line_span(1))
                    .message(format!(
                        "forbidden contract {:?} blocks transitive path {} -> {}",
                        rule.name, src.path, dst.path
                    ))
                    .maybe_note(rule.because.clone())
                    .related(vec![RelatedLocation {
                        path: dst.path.clone(),
                        span: line_span(1),
                        message: "forbidden transitive target".to_owned(),
                    }])
                    .build(),
            );
        }
    }
}

fn evaluate_independence(
    graph: &ModuleGraph,
    config: &ArchConfig,
    diags: &mut Vec<Diagnostic>,
    evidence: EvidenceState,
    degraded: &mut Vec<String>,
) -> Result<(), KibanError> {
    for rule in &config.independence {
        if rule.severity == Severity::Off {
            continue;
        }
        let slice_re = compile_slice_regex(rule)?;
        let mut used_waivers = BTreeSet::new();
        for edge in &graph.edges {
            if edge.is_dev {
                continue;
            }
            let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
            else {
                continue;
            };
            if !independence_violates(rule, slice_re.as_ref(), &src.path, &dst.path) {
                continue;
            }
            if let Some(w_idx) = matches_waiver(&rule.ignore_imports, &src.path, &dst.path) {
                used_waivers.insert(w_idx);
                continue;
            }
            diags.push(edge_diag(
                "arch/independence",
                rule.severity,
                src,
                dst,
                edge,
                format!(
                    "independence contract {:?} blocks cross-slice import {} -> {}",
                    rule.name, src.path, dst.path
                ),
                rule.because.as_deref(),
            ));
        }
        emit_stale_waivers(
            &rule.name,
            &rule.ignore_imports,
            &used_waivers,
            config.on_stale_waiver,
            evidence,
            degraded,
            diags,
        );
    }
    Ok(())
}

fn evaluate_protected(
    graph: &ModuleGraph,
    config: &ArchConfig,
    diags: &mut Vec<Diagnostic>,
    evidence: EvidenceState,
    degraded: &mut Vec<String>,
) {
    for rule in &config.protected {
        if rule.severity == Severity::Off {
            continue;
        }
        let mut used_waivers = BTreeSet::new();
        for edge in &graph.edges {
            if edge.is_dev {
                continue;
            }
            let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
            else {
                continue;
            };
            if !protected_violates(rule, &src.path, &dst.path) {
                continue;
            }
            if let Some(w_idx) = matches_waiver(&rule.ignore_imports, &src.path, &dst.path) {
                used_waivers.insert(w_idx);
                continue;
            }
            diags.push(edge_diag(
                "arch/protected",
                rule.severity,
                src,
                dst,
                edge,
                format!(
                    "protected contract {:?} requires importing facade instead of {}",
                    rule.name, dst.path
                ),
                rule.because.as_deref(),
            ));
        }
        emit_stale_waivers(
            &rule.name,
            &rule.ignore_imports,
            &used_waivers,
            config.on_stale_waiver,
            evidence,
            degraded,
            diags,
        );
    }
}

fn evaluate_required(
    graph: &ModuleGraph,
    config: &ArchConfig,
    diags: &mut Vec<Diagnostic>,
    evidence: EvidenceState,
    degraded: &mut Vec<String>,
) {
    if !config.required.is_empty() && evidence == EvidenceState::Incomplete {
        degraded.push("arch/required".to_owned());
    }
    for rule in &config.required {
        if rule.severity == Severity::Off {
            continue;
        }
        for node in &graph.nodes {
            if node.role == ModuleRole::External || !matches_any_pattern(&rule.from, &node.path) {
                continue;
            }
            let targets: Vec<&str> = graph
                .neighbors(node.id)
                .iter()
                .filter_map(|&dst_id| graph.nodes.get(dst_id).map(|d| d.path.as_str()))
                .collect();
            for req in &rule.must_import {
                let satisfied = targets.iter().any(|t| pattern_matches(req, t));
                if !satisfied {
                    diags.push(
                        Diagnostic::builder()
                            .rule_id("arch/required")
                            .severity(rule.severity)
                            .path(node.path.as_str())
                            .span(line_span(1))
                            .message(format!(
                                "required contract {:?}: {} must import {req:?}",
                                rule.name, node.path
                            ))
                            .maybe_note(rule.because.clone())
                            .build(),
                    );
                }
            }
        }
    }
}

fn evaluate_coupling_and_sdp(
    graph: &ModuleGraph,
    config: &ArchConfig,
    diags: &mut Vec<Diagnostic>,
) {
    for node in &graph.nodes {
        if node.role == ModuleRole::External || node.role == ModuleRole::Test {
            continue;
        }
        let (ca, ce, _) = graph.martin_metrics(node.id);
        if let Some(cap) = config.max_fan_in
            && ca > cap
        {
            diags.push(Diagnostic {
                rule_id: "arch/fan-in".to_owned(),
                severity: Severity::Warn,
                path: node.path.clone(),
                span: line_span(1),
                message: format!("fan-in Ca={ca} exceeds cap {cap}"),
                note: Some("split shared responsibilities or adjust max_fan_in".to_owned()),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
        let effective_fan_out = config
            .max_fan_out_overrides
            .iter()
            .find(|ov| pattern_matches(&ov.glob, &node.path))
            .map_or(config.max_fan_out, |ov| Some(ov.max_fan_out));
        if let Some(cap) = effective_fan_out
            && ce > cap
        {
            diags.push(Diagnostic {
                rule_id: "arch/fan-out".to_owned(),
                severity: Severity::Warn,
                path: node.path.clone(),
                span: line_span(1),
                message: format!("fan-out Ce={ce} exceeds cap {cap}"),
                note: Some(
                    "reduce direct dependencies or add a max_fan_out_overrides glob".to_owned(),
                ),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
    }

    if config.enforce_sdp {
        for edge in &graph.edges {
            if edge.is_dev {
                continue;
            }
            let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
            else {
                continue;
            };
            if src.role == ModuleRole::External || dst.role == ModuleRole::External {
                continue;
            }
            let (_, _, i_src) = graph.martin_metrics(src.id);
            let (_, _, i_dst) = graph.martin_metrics(dst.id);
            if i_dst > i_src + 0.05 {
                diags.push(edge_diag(
                    "arch/sdp",
                    Severity::Warn,
                    src,
                    dst,
                    edge,
                    format!(
                        "stable module {} (I={i_src:.2}) depends on less stable {} (I={i_dst:.2})",
                        src.path, dst.path
                    ),
                    Some("depend in the direction of stability (I_src >= I_dst)"),
                ));
            }
        }
    }
}

fn evaluate_disjoint_packages(graph: &ModuleGraph, diags: &mut Vec<Diagnostic>) {
    let mut owners: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for node in &graph.nodes {
        if node.role != ModuleRole::External && node.role != ModuleRole::Test {
            owners.entry(node.owner.clone()).or_default().push(node.id);
        }
    }
    for (owner, members) in owners {
        if members.len() < 2 {
            continue;
        }
        let member_set: BTreeSet<usize> = members.iter().copied().collect();
        let mut seen = BTreeSet::new();
        let mut components = 0usize;
        for &start in &members {
            if !seen.insert(start) {
                continue;
            }
            components += 1;
            let mut queue = VecDeque::from([start]);
            while let Some(cur) = queue.pop_front() {
                for &nxt in graph.neighbors(cur).iter().chain(graph.rev_neighbors(cur)) {
                    if member_set.contains(&nxt) && seen.insert(nxt) {
                        queue.push_back(nxt);
                    }
                }
            }
        }
        if components > 1
            && let Some(first_path) = members
                .first()
                .and_then(|&id| graph.nodes.get(id).map(|n| n.path.clone()))
        {
            diags.push(Diagnostic {
                rule_id: "arch/disjoint-package".to_owned(),
                severity: Severity::Warn,
                path: first_path,
                span: line_span(1),
                message: format!(
                    "package {owner:?} splits into {components} disconnected module components"
                ),
                note: Some(
                    "consider splitting unrelated modules into separate packages".to_owned(),
                ),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
    }
}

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

fn build_prod_adj(graph: &ModuleGraph) -> Vec<Vec<usize>> {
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

fn reachable_prod_nodes(prod_adj: &[Vec<usize>], start: usize) -> BTreeSet<usize> {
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

fn emit_stale_waivers(
    rule_name: &str,
    waivers: &[(String, String)],
    used: &BTreeSet<usize>,
    severity: Severity,
    evidence: EvidenceState,
    degraded: &mut Vec<String>,
    diags: &mut Vec<Diagnostic>,
) {
    if waivers.is_empty() || severity == Severity::Off {
        return;
    }
    if evidence == EvidenceState::Incomplete {
        degraded.push("arch/stale-waiver".to_owned());
    }
    for (idx, (src, dst)) in waivers.iter().enumerate() {
        if !used.contains(&idx) {
            diags.push(Diagnostic {
                rule_id: "arch/stale-waiver".to_owned(),
                severity,
                path: ".kiban/init.luau".to_owned(),
                span: line_span(1),
                message: format!(
                    "stale ignore_imports waiver in {rule_name:?}: {src} -> {dst} matched zero edges"
                ),
                note: Some("remove the stale waiver or adjust on_stale_waiver".to_owned()),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
    }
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

fn edge_diag(
    rule_id: &str,
    severity: Severity,
    src: &ModuleNode,
    dst: &ModuleNode,
    edge: &ModuleEdge,
    message: String,
    because: Option<&str>,
) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        severity,
        path: src.path.clone(),
        span: line_span(edge.line.max(1)),
        message,
        note: because.map(str::to_owned),
        fix: None,
        related: vec![RelatedLocation {
            path: dst.path.clone(),
            span: line_span(1),
            message: format!("imported via {:?}", edge.raw_specifier),
        }],
        rich_message: None,
        rich_note: None,
    }
}
