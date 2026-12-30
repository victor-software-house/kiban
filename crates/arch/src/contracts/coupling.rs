//! Fan caps, stability checks, and package splits.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kiban_core::{diagnostic::Diagnostic, plan::Severity};

use super::{edge_diag, predicates::pattern_matches};
use crate::{
    config::ArchConfig,
    graph::{ModuleGraph, ModuleRole},
    line_span,
};

pub(super) fn evaluate_coupling_and_sdp(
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

pub(super) fn evaluate_disjoint_packages(graph: &ModuleGraph, diags: &mut Vec<Diagnostic>) {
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
