//! Matching parsed inline suppressions against diagnostics and unused audits.

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::{
    diagnostic::{Diagnostic, Span, TextEdit},
    plan::{AuditLevel, DisableConfig, Severity},
};

use super::{
    FileSuppressions, LEGACY_TOKEN, MISSING_REASON_RULE, SuppressionScope, UNUSED_SUPPRESSION_RULE,
};

struct BlockInterval<'a> {
    lines: (usize, usize),
    max_end: usize,
    rule_id: &'a str,
    entry_idx: usize,
}

/// Mutes matched findings and flags unused tags with default rules.
#[must_use]
pub fn apply_suppressions(
    path: &str,
    suppressions: &FileSuppressions,
    diagnostics: Vec<Diagnostic>,
) -> Vec<Diagnostic> {
    apply_suppressions_with_config(path, suppressions, diagnostics, &DisableConfig::default())
}

/// Mutes matched findings by line or range and flags unused tags.
#[must_use]
pub fn apply_suppressions_with_config(
    path: &str,
    suppressions: &FileSuppressions,
    diagnostics: Vec<Diagnostic>,
    config: &DisableConfig,
) -> Vec<Diagnostic> {
    let mut line_lookup: BTreeMap<(usize, &str), Vec<usize>> = BTreeMap::new();
    let mut block_intervals: Vec<BlockInterval<'_>> = Vec::new();

    for (idx, entry) in suppressions.entries.iter().enumerate() {
        match entry.scope {
            SuppressionScope::Line(target_line) => {
                for rule_id in &entry.rule_ids {
                    line_lookup
                        .entry((target_line, rule_id.as_str()))
                        .or_default()
                        .push(idx);
                }
            }
            SuppressionScope::Block {
                start_line,
                end_line,
            } => {
                for rule_id in &entry.rule_ids {
                    block_intervals.push(BlockInterval {
                        lines: (start_line, end_line),
                        max_end: end_line,
                        rule_id: rule_id.as_str(),
                        entry_idx: idx,
                    });
                }
            }
        }
    }

    // Build augmented sorted interval tree by sorting on start_line and
    // recording running prefix max_end for O(log N + K) pruning.
    block_intervals.sort_unstable_by_key(|interval| interval.lines);
    let mut running_max = 0usize;
    for interval in &mut block_intervals {
        running_max = running_max.max(interval.lines.1);
        interval.max_end = running_max;
    }

    let mut used: BTreeSet<(usize, &str)> = BTreeSet::new();
    let mut kept = Vec::with_capacity(diagnostics.len() + suppressions.errors.len());

    for diag in diagnostics {
        let mut matched = false;
        let line_key = (diag.span.line, diag.rule_id.as_str());
        if let Some(indices) = line_lookup.get(&line_key) {
            matched = true;
            for &idx in indices {
                mark_used(suppressions, idx, &diag.rule_id, &mut used);
            }
        }

        let diag_start = diag.span.line;
        let diag_end = diag.span.end_line.max(diag_start);
        // Binary search the rightmost interval whose start_line <= diag_end.
        let upper = block_intervals.partition_point(|iv| iv.lines.0 <= diag_end);
        for iv in block_intervals.get(..upper).unwrap_or(&[]).iter().rev() {
            if iv.max_end < diag_start {
                break;
            }
            if iv.lines.1 >= diag_start && iv.rule_id == diag.rule_id.as_str() {
                matched = true;
                mark_used(suppressions, iv.entry_idx, &diag.rule_id, &mut used);
            }
        }

        if !matched {
            kept.push(diag);
        }
    }

    kept.extend(suppressions.errors.iter().cloned());

    for (idx, entry) in suppressions.entries.iter().enumerate() {
        let unused_severity = if entry.structured {
            audit_to_severity(config.on_unused_disable)
        } else {
            Some(Severity::Error)
        };
        let Some(severity) = unused_severity else {
            continue;
        };
        for rule_id in &entry.rule_ids {
            if !used.contains(&(idx, rule_id.as_str())) {
                let structured_prefix =
                    if config.prefix.is_empty() { "kiban-disable" } else { config.prefix.as_str() };
                let label = if entry.structured { structured_prefix } else { LEGACY_TOKEN };
                kept.push(Diagnostic {
                    rule_id: UNUSED_SUPPRESSION_RULE.to_owned(),
                    path: path.to_owned(),
                    span: entry.span,
                    severity,
                    message: format!("unused {label} for rule {rule_id:?}"),
                    note: Some("Remove stale suppressions once the finding is gone.".to_owned()),
                    fix: if entry.structured && entry.rule_ids.len() == 1 {
                        entry.removal_edit.clone()
                    } else {
                        None
                    },
                    related: Vec::new(),
                    rich_message: None,
                    rich_note: None,
                });
            }
        }
    }

    kept
}

fn mark_used<'a>(
    suppressions: &'a FileSuppressions,
    idx: usize,
    rule_id: &str,
    used: &mut BTreeSet<(usize, &'a str)>,
) {
    let Some(entry) = suppressions.entries.get(idx) else {
        return;
    };
    for candidate in &entry.rule_ids {
        if candidate == rule_id {
            used.insert((idx, candidate.as_str()));
        }
    }
}

pub(super) fn maybe_push_missing_reason(
    path: &str,
    span: Span,
    reason: Option<&str>,
    config: &DisableConfig,
    errors: &mut Vec<Diagnostic>,
) {
    let has_reason = reason.is_some_and(|text| !text.trim().is_empty());
    let Some(severity) = (!has_reason)
        .then(|| audit_to_severity(config.on_missing_reason))
        .flatten()
    else {
        return;
    };
    errors.push(Diagnostic {
        rule_id: MISSING_REASON_RULE.to_owned(),
        path: path.to_owned(),
        span,
        severity,
        message: "suppression directive is missing a reason after `--`".to_owned(),
        note: Some("Add `-- <reason>` explaining why this rule is disabled here.".to_owned()),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    });
}

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}

/// Builds a safe edit that removes a comment.
/// Inserts one space when removal would glue two tokens together.
pub(super) fn build_safe_removal_edit(source: &[u8], span: Span) -> TextEdit {
    let start = span.byte_start.min(source.len());
    let end = span.byte_end.min(source.len());
    let left_byte = start
        .checked_sub(1)
        .and_then(|idx| source.get(idx))
        .copied();
    let right_byte = source.get(end).copied();

    let needs_space =
        left_byte.is_some_and(is_token_glue_byte) && right_byte.is_some_and(is_token_glue_byte);

    TextEdit {
        byte_start: start,
        byte_end: end,
        replacement: if needs_space { " ".to_owned() } else { String::new() },
    }
}

const fn is_token_glue_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'_' | b'$' | b'+' | b'-' | b'*' | b'/' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|'
        )
}
