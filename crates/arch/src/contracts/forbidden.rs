//! Checks for blocked direct and deep imports.

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation},
    plan::Severity,
};

use super::{
    EvidenceState, edge_diag, emit_stale_waivers,
    predicates::{build_prod_adj, matches_any_pattern, matches_waiver, reachable_prod_nodes},
};
use crate::{
    config::{ArchConfig, ForbiddenRule},
    graph::{ModuleGraph, ModuleRole},
    line_span,
};

pub(super) fn evaluate_forbidden(
    graph: &ModuleGraph,
    config: &ArchConfig,
    diags: &mut Vec<Diagnostic>,
    evidence: EvidenceState,
    degraded: &mut Vec<String>,
) {
    let has_transitive_rule = config
        .forbidden
        .iter()
        .any(|rule| rule.meta.severity != Severity::Off && !rule.allow_indirect_imports);
    let direct_pairs: BTreeSet<(usize, usize)> = if has_transitive_rule {
        graph.edges.iter().map(|e| (e.from, e.to)).collect()
    } else {
        BTreeSet::new()
    };
    let prod_adj = if has_transitive_rule { build_prod_adj(graph) } else { Vec::new() };
    let mut reach_cache: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();

    for rule in &config.forbidden {
        if rule.meta.severity == Severity::Off {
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
                rule.meta.severity,
                src,
                dst,
                edge,
                format!(
                    "forbidden contract {:?} blocks {} importing {}",
                    rule.meta.name, src.path, dst.path
                ),
                rule.meta.because.as_deref(),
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
            &rule.meta.name,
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
                    .severity(rule.meta.severity)
                    .path(src.path.as_str())
                    .span(line_span(1))
                    .message(format!(
                        "forbidden contract {:?} blocks transitive path {} -> {}",
                        rule.meta.name, src.path, dst.path
                    ))
                    .maybe_note(rule.meta.because.clone())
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
