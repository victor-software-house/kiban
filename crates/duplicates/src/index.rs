//! Cross-file clone index, span pruning, and baseline checks.

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::cache::DuplicateFragment;
use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::plan::Severity;

use crate::config::{DUPLICATES_RULE, DuplicateConfig};

const BASELINE_REL_PATH: &str = ".kiban/baseline.toml";

#[derive(Debug, Clone)]
struct Occurrence<'a> {
    path: &'a str,
    span: Span,
    tokens: usize,
    lines: usize,
}

struct CloneGroup<'a> {
    fingerprint: String,
    tokens: usize,
    lines: usize,
    occurrences: Vec<Occurrence<'a>>,
}

/// Groups matching fragments, prunes nested spans, and checks caps.
#[must_use]
pub fn detect_duplicates(
    files: &[(&str, &[DuplicateFragment])],
    config: &DuplicateConfig,
    baseline: &BTreeMap<String, usize>,
) -> Vec<Diagnostic> {
    let mut by_key: BTreeMap<(&str, &str), Vec<Occurrence<'_>>> = BTreeMap::new();
    for &(path, fragments) in files {
        for frag in fragments {
            if frag.tokens < config.warn_tokens || frag.lines < config.warn_lines {
                continue;
            }
            by_key
                .entry((frag.language.as_str(), frag.digest.as_str()))
                .or_default()
                .push(Occurrence {
                    path,
                    span: frag.span,
                    tokens: frag.tokens,
                    lines: frag.lines,
                });
        }
    }

    let mut groups = Vec::new();
    for ((lang, digest), mut occs) in by_key {
        occs.sort_by(|a, b| {
            a.path
                .cmp(b.path)
                .then_with(|| a.span.byte_start.cmp(&b.span.byte_start))
                .then_with(|| b.span.byte_end.cmp(&a.span.byte_end))
        });
        let non_overlapping = drop_overlapping(occs);
        if non_overlapping.len() < config.warn_occurrences {
            continue;
        }
        let max_tokens = non_overlapping.iter().map(|o| o.tokens).max().unwrap_or(0);
        let max_lines = non_overlapping.iter().map(|o| o.lines).max().unwrap_or(0);
        let short_hash = digest.get(..digest.len().min(16)).unwrap_or(digest);
        groups.push(CloneGroup {
            fingerprint: format!("{lang}:{short_hash}"),
            tokens: max_tokens,
            lines: max_lines,
            occurrences: non_overlapping,
        });
    }

    groups.sort_by(|a, b| {
        b.tokens
            .cmp(&a.tokens)
            .then_with(|| b.lines.cmp(&a.lines))
            .then_with(|| b.occurrences.len().cmp(&a.occurrences.len()))
            .then_with(|| a.fingerprint.cmp(&b.fingerprint))
    });

    let mut accepted: Vec<CloneGroup<'_>> = Vec::new();
    let mut covered_by_file: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for mut candidate in groups {
        candidate.occurrences.retain(|occ| {
            covered_by_file
                .get(occ.path)
                .is_none_or(|spans| !overlaps_any(occ.span.byte_start, occ.span.byte_end, spans))
        });
        if candidate.occurrences.len() < config.warn_occurrences {
            continue;
        }
        for occ in &candidate.occurrences {
            covered_by_file
                .entry(occ.path)
                .or_default()
                .push((occ.span.byte_start, occ.span.byte_end));
        }
        accepted.push(candidate);
    }

    emit_diagnostics(&accepted, config, baseline)
}

fn drop_overlapping(occs: Vec<Occurrence<'_>>) -> Vec<Occurrence<'_>> {
    let mut kept: Vec<Occurrence<'_>> = Vec::with_capacity(occs.len());
    for occ in occs {
        let overlaps_prev = kept
            .last()
            .is_some_and(|prev| prev.path == occ.path && occ.span.byte_start < prev.span.byte_end);
        if !overlaps_prev {
            kept.push(occ);
        }
    }
    kept
}

fn overlaps_any(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|&(acc_start, acc_end)| start < acc_end && acc_start < end)
}

fn emit_diagnostics(
    groups: &[CloneGroup<'_>],
    config: &DuplicateConfig,
    baseline: &BTreeMap<String, usize>,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut seen_baseline = BTreeSet::new();

    for group in groups {
        let count = group.occurrences.len();
        let is_error = count >= config.error_occurrences
            || group.tokens >= config.error_tokens
            || group.lines >= config.error_lines;

        if let Some(&cap) = baseline.get(&group.fingerprint) {
            seen_baseline.insert(group.fingerprint.as_str());
            if count == cap {
                continue;
            }
            if count < cap {
                out.push(baseline_diag(format!(
                    "loose duplicate baseline cap for {} (baseline {cap}, actual {count}); tighten to {count}",
                    group.fingerprint
                )));
                continue;
            }
            emit_group_occurrences(
                group,
                Severity::Error,
                &format!(
                    "duplicate code block ({} lines, {} tokens, {count} copies) grew past baseline {cap}",
                    group.lines, group.tokens
                ),
                &mut out,
            );
            continue;
        }

        let severity = if is_error { Severity::Error } else { Severity::Warn };
        let message = format!(
            "duplicate code block ({} lines, {} tokens, {count} copies); extract a shared helper",
            group.lines, group.tokens
        );
        emit_group_occurrences(group, severity, &message, &mut out);
    }

    for (fingerprint, &cap) in baseline {
        if !seen_baseline.contains(fingerprint.as_str()) {
            out.push(baseline_diag(format!(
                "stale duplicate baseline entry {fingerprint} (was {cap} copies); remove it"
            )));
        }
    }

    out
}

fn emit_group_occurrences(
    group: &CloneGroup<'_>,
    severity: Severity,
    message: &str,
    out: &mut Vec<Diagnostic>,
) {
    for (idx, occ) in group.occurrences.iter().enumerate() {
        let peers: Vec<String> = group
            .occurrences
            .iter()
            .enumerate()
            .filter(|&(other_idx, _)| other_idx != idx)
            .map(|(_, peer)| format!("{}:{}..{}", peer.path, peer.span.line, peer.span.end_line))
            .collect();
        let note = Some(format!(
            "Also found at: {} (fingerprint {})",
            peers.join(", "),
            group.fingerprint
        ));
        out.push(Diagnostic {
            rule_id: DUPLICATES_RULE.to_owned(),
            path: occ.path.to_owned(),
            span: occ.span,
            severity,
            message: message.to_owned(),
            note,
            fix: None,
        });
    }
}

fn baseline_diag(message: String) -> Diagnostic {
    Diagnostic {
        rule_id: DUPLICATES_RULE.to_owned(),
        path: BASELINE_REL_PATH.to_owned(),
        span: Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        },
        severity: Severity::Error,
        message,
        note: Some("Update or remove the entry in .kiban/baseline.toml.".to_owned()),
        fix: None,
    }
}
