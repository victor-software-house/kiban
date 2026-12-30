//! Plane A boundary rules, policy examples, waivers, and coupling metrics.

mod coupling;
mod examples;
pub mod extract_guard;
mod forbidden;
mod predicates;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation},
    error::KibanError,
    plan::Severity,
};

pub(crate) use self::predicates::{matches_any_pattern, pattern_matches, protected_violates};
use self::{
    coupling::{evaluate_coupling_and_sdp, evaluate_disjoint_packages},
    forbidden::evaluate_forbidden,
    predicates::{compile_slice_regex, independence_violates, layer_edge_violates, matches_waiver},
};
pub use self::{
    examples::validate_policy_examples,
    extract_guard::{BoundaryCheckResult, simulate_extract_boundaries},
};
use crate::{
    config::ArchConfig,
    graph::{ModuleEdge, ModuleGraph, ModuleNode, ModuleRole},
    line_span,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EvidenceState {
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
        if spec.meta.severity == Severity::Off {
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
                spec.meta.severity,
                src,
                dst,
                edge,
                format!(
                    "layer contract {:?} forbids {} importing {}",
                    spec.meta.name, src.path, dst.path
                ),
                spec.meta.because.as_deref(),
            ));
        }
        emit_stale_waivers(
            &spec.meta.name,
            &spec.ignore_imports,
            &used_waivers,
            config.on_stale_waiver,
            evidence,
            degraded,
            diags,
        );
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
        if rule.meta.severity == Severity::Off {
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
                rule.meta.severity,
                src,
                dst,
                edge,
                format!(
                    "independence contract {:?} blocks cross-slice import {} -> {}",
                    rule.meta.name, src.path, dst.path
                ),
                rule.meta.because.as_deref(),
            ));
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
        if rule.meta.severity == Severity::Off {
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
                rule.meta.severity,
                src,
                dst,
                edge,
                format!(
                    "protected contract {:?} requires importing facade instead of {}",
                    rule.meta.name, dst.path
                ),
                rule.meta.because.as_deref(),
            ));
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
        if rule.meta.severity == Severity::Off {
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
                            .severity(rule.meta.severity)
                            .path(node.path.as_str())
                            .span(line_span(1))
                            .message(format!(
                                "required contract {:?}: {} must import {req:?}",
                                rule.meta.name, node.path
                            ))
                            .maybe_note(rule.meta.because.clone())
                            .build(),
                    );
                }
            }
        }
    }
}

pub(super) fn emit_stale_waivers(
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

pub(super) fn edge_diag(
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
