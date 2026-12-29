//! Observed boundary diffs and diff guards for changed branches.

pub mod history;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation},
    plan::Severity,
};

use crate::{
    config::{DiffGuardConfig, ObservedConfig},
    graph::{ModuleGraph, ModuleRole},
    line_span,
};

/// Computes first-ever `(source_dir, target_dir)` and `(source_owner,
/// target_owner)` crossings present in `current` that did not exist in
/// `baseline`.
#[must_use]
pub fn diff_observed_boundaries(
    baseline: &ModuleGraph,
    current: &ModuleGraph,
    config: &ObservedConfig,
) -> Vec<Diagnostic> {
    if !config.enabled || config.severity == Severity::Off {
        return Vec::new();
    }
    let depth = config.depth.max(1);
    let base_dir_pairs = collect_dir_pairs(baseline, depth);
    let base_owner_pairs = collect_owner_pairs(baseline);

    let mut seen_new_dirs = BTreeSet::new();
    let mut seen_new_owners = BTreeSet::new();
    let mut diags = Vec::new();

    for edge in &current.edges {
        if edge.is_dev {
            continue;
        }
        let (Some(src), Some(dst)) = (current.nodes.get(edge.from), current.nodes.get(edge.to))
        else {
            continue;
        };
        if src.role == ModuleRole::External || dst.role == ModuleRole::External {
            continue;
        }
        let src_dir = dir_prefix(&src.path, depth);
        let dst_dir = dir_prefix(&dst.path, depth);
        if src_dir != dst_dir {
            let pair = (src_dir.clone(), dst_dir.clone());
            if !base_dir_pairs.contains(&pair) && seen_new_dirs.insert(pair) {
                diags.push(Diagnostic {
                    rule_id: "arch/observed-boundary".to_owned(),
                    severity: config.severity,
                    path: src.path.clone(),
                    span: line_span(edge.line.max(1)),
                    message: format!("first-ever directory crossing: {src_dir} -> {dst_dir}"),
                    note: Some(
                        "new cross-directory dependency not observed in baseline".to_owned(),
                    ),
                    fix: None,
                    related: vec![RelatedLocation {
                        path: dst.path.clone(),
                        span: line_span(1),
                        message: format!("new target via {:?}", edge.raw_specifier),
                    }],
                    rich_message: None,
                    rich_note: None,
                });
            }
        }
        if src.owner != dst.owner {
            let owner_pair = (src.owner.clone(), dst.owner.clone());
            if !base_owner_pairs.contains(&owner_pair) && seen_new_owners.insert(owner_pair) {
                diags.push(Diagnostic {
                    rule_id: "arch/observed-boundary".to_owned(),
                    severity: config.severity,
                    path: src.path.clone(),
                    span: line_span(edge.line.max(1)),
                    message: format!(
                        "first-ever crate/package crossing: {} -> {}",
                        src.owner, dst.owner
                    ),
                    note: Some("new cross-package dependency not observed in baseline".to_owned()),
                    fix: None,
                    related: vec![RelatedLocation {
                        path: dst.path.clone(),
                        span: line_span(1),
                        message: format!("target owner {}", dst.owner),
                    }],
                    rich_message: None,
                    rich_note: None,
                });
            }
        }
    }

    diags
}

/// Scans a unified diff for added inline disables, skipped tests, and weaker
/// `.kiban/init.luau` rule levels.
#[must_use]
pub fn scan_unified_diff_regressions(
    unified_diff: &str,
    config: &DiffGuardConfig,
) -> Vec<Diagnostic> {
    if !config.enabled || config.severity == Severity::Off {
        return Vec::new();
    }

    let mut diags = Vec::new();
    let mut current_file = String::new();
    let mut current_line = 0usize;
    let mut remaining_new_lines = 0usize;

    for raw in unified_diff.lines() {
        if remaining_new_lines == 0 {
            if let Some(rest) = raw.strip_prefix("+++ b/") {
                rest.trim().clone_into(&mut current_file);
                continue;
            }
            if raw.starts_with("@@ ") {
                if let Some((new_start, new_count)) = parse_hunk_new_range(raw) {
                    current_line = new_start;
                    remaining_new_lines = new_count;
                }
                continue;
            }
            continue;
        }
        if raw.starts_with('-') || raw.starts_with('\\') {
            continue;
        }
        if raw.starts_with(' ') {
            current_line += 1;
            remaining_new_lines = remaining_new_lines.saturating_sub(1);
            continue;
        }
        if let Some(added) = raw.strip_prefix('+') {
            let line_no = current_line.max(1);
            current_line += 1;
            remaining_new_lines = remaining_new_lines.saturating_sub(1);

            if let Some(pat) = config
                .disable_patterns
                .iter()
                .find(|p| !p.is_empty() && added.contains(p.as_str()))
            {
                diags.push(Diagnostic {
                    rule_id: "arch/diff-disable".to_owned(),
                    severity: config.severity,
                    path: current_file.clone(),
                    span: line_span(line_no),
                    message: format!("diff introduces inline disable directive ({pat})"),
                    note: Some("resolve the underlying rule or justify in review".to_owned()),
                    fix: None,
                    related: Vec::new(),
                    rich_message: None,
                    rich_note: None,
                });
            }

            if let Some(pat) = config
                .skipped_test_patterns
                .iter()
                .find(|p| !p.is_empty() && added.contains(p.as_str()))
            {
                diags.push(Diagnostic {
                    rule_id: "arch/diff-skipped-test".to_owned(),
                    severity: config.severity,
                    path: current_file.clone(),
                    span: line_span(line_no),
                    message: format!("diff introduces skipped test marker ({pat})"),
                    note: Some("keep tests active instead of skipping them".to_owned()),
                    fix: None,
                    related: Vec::new(),
                    rich_message: None,
                    rich_note: None,
                });
            }

            if config.guard_config_weakening
                && (current_file.ends_with(".kiban/init.luau") || current_file == "kiban.luau")
                && is_config_weakening_line(added)
            {
                diags.push(Diagnostic {
                    rule_id: "arch/diff-config-weakened".to_owned(),
                    severity: config.severity,
                    path: current_file.clone(),
                    span: line_span(line_no),
                    message: "diff weakens a rule severity in kiban config".to_owned(),
                    note: Some("verify intentional severity downgrade".to_owned()),
                    fix: None,
                    related: Vec::new(),
                    rich_message: None,
                    rich_note: None,
                });
            }
        } else {
            current_line += 1;
            remaining_new_lines = remaining_new_lines.saturating_sub(1);
        }
    }

    diags
}

fn is_config_weakening_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with("--") {
        return false;
    }
    trimmed.contains(r#"= "off""#)
        || trimmed.contains(r#"= "warn""#)
        || trimmed.contains("disable(")
        || trimmed.contains(r#"severity = "off""#)
        || trimmed.contains(r#"severity = "warn""#)
}

fn parse_hunk_new_range(header: &str) -> Option<(usize, usize)> {
    let plus = header.find('+')?;
    let tail = header.get(plus + 1..)?;
    let span = tail.split_whitespace().next()?;
    match span.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((span.parse().ok()?, 1)),
    }
}

fn collect_dir_pairs(graph: &ModuleGraph, depth: usize) -> BTreeSet<(String, String)> {
    let mut set = BTreeSet::new();
    for edge in &graph.edges {
        if edge.is_dev {
            continue;
        }
        if let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
            && src.role != ModuleRole::External
            && dst.role != ModuleRole::External
        {
            let a = dir_prefix(&src.path, depth);
            let b = dir_prefix(&dst.path, depth);
            if a != b {
                set.insert((a, b));
            }
        }
    }
    set
}

fn collect_owner_pairs(graph: &ModuleGraph) -> BTreeSet<(String, String)> {
    let mut set = BTreeSet::new();
    for edge in &graph.edges {
        if edge.is_dev {
            continue;
        }
        if let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to))
            && src.role != ModuleRole::External
            && dst.role != ModuleRole::External
            && src.owner != dst.owner
        {
            set.insert((src.owner.clone(), dst.owner.clone()));
        }
    }
    set
}

fn dir_prefix(path: &str, depth: usize) -> String {
    let dir = path.rsplit_once('/').map_or(".", |(d, _)| d);
    let parts: Vec<&str> = dir
        .split('/')
        .filter(|s| !s.is_empty())
        .take(depth)
        .collect();
    if parts.is_empty() { ".".to_owned() } else { parts.join("/") }
}
