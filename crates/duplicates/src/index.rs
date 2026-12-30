//! Groups clone hits across files, prunes spans, and checks caps.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use kiban_core::{
    cache::DuplicateFragment,
    diagnostic::{Diagnostic, RelatedLocation, Span},
    plan::Severity,
};
use serde::{Deserialize, Serialize};

use crate::{
    config::{DUPLICATES_RULE, DuplicateConfig},
    tiers::{
        CloneOccurrence, DetectedGroup, detect_tier2_gapped, detect_tier3_near_miss,
        rank_canonical_copy,
    },
};

const BASELINE_REL_PATH: &str = ".kiban/baseline.toml";

/// Token and line size metrics for a clone site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteMetrics {
    /// Token count of this site.
    pub tokens: usize,
    /// Line count of this site.
    pub lines: usize,
}

impl SiteMetrics {
    /// Builds token and line metrics for one clone site.
    #[must_use]
    pub const fn new(tokens: usize, lines: usize) -> Self {
        Self { tokens, lines }
    }
}

/// Stable identifier and detection tier shared across clone cluster views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneIdentity {
    /// Stable cluster fingerprint (`<lang>:<hash>`).
    pub fingerprint: String,
    /// Detection tier (`1`, `2`, or `3`).
    pub tier: u8,
}

impl CloneIdentity {
    /// Creates a clone cluster identity from its fingerprint and tier.
    #[must_use]
    pub fn new(fingerprint: impl Into<String>, tier: u8) -> Self {
        Self {
            fingerprint: fingerprint.into(),
            tier,
        }
    }
}

/// One occurrence inside a detected clone cluster exported for refactoring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusterSite {
    /// Repository-relative POSIX path.
    pub path: String,
    /// Exact source span in the file.
    pub span: Span,
    /// Token and line size metrics of this site.
    pub metrics: SiteMetrics,
}

/// One Tier-1, Tier-2, or Tier-3 clone cluster with exact byte spans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneCluster {
    /// Stable fingerprint and detection tier of this cluster.
    pub identity: CloneIdentity,
    /// Occurrences ordered deterministically by path and byte offset.
    pub sites: Vec<ClusterSite>,
}

/// Groups matching fragments across Tiers 1, 2, and 3 and returns structured
/// clone clusters with exact spans for anti-unification refactoring.
#[must_use]
pub fn detect_clone_clusters(
    files: &[(&str, &[DuplicateFragment])],
    config: &DuplicateConfig,
) -> Vec<CloneCluster> {
    collect_accepted_groups(files, config)
        .into_iter()
        .map(|group| CloneCluster {
            identity: group.identity,
            sites: group
                .occurrences
                .into_iter()
                .map(|occ| ClusterSite {
                    path: occ.path.to_owned(),
                    span: occ.fragment.span,
                    metrics: SiteMetrics::new(occ.fragment.tokens, occ.fragment.lines),
                })
                .collect(),
        })
        .collect()
}

/// Groups matching fragments across Tiers 1, 2, and 3, prunes nested spans,
/// ranks canonical copies, and checks baseline caps.
#[must_use]
pub fn detect_duplicates(
    files: &[(&str, &[DuplicateFragment])],
    config: &DuplicateConfig,
    baseline: &BTreeMap<String, usize>,
) -> Vec<Diagnostic> {
    detect_duplicates_with_fan_in(files, config, baseline, &BTreeMap::new())
}

/// Runs three-tier clone detection using caller `fan_in_by_symbol` counts from
/// `kiban-index` for canonical-copy hints.
#[must_use]
pub fn detect_duplicates_with_fan_in(
    files: &[(&str, &[DuplicateFragment])],
    config: &DuplicateConfig,
    baseline: &BTreeMap<String, usize>,
    fan_in_by_symbol: &BTreeMap<String, usize>,
) -> Vec<Diagnostic> {
    let accepted = collect_accepted_groups(files, config);
    emit_diagnostics(&accepted, config, baseline, fan_in_by_symbol)
}

fn collect_accepted_groups<'a>(
    files: &[(&'a str, &'a [DuplicateFragment])],
    config: &DuplicateConfig,
) -> Vec<DetectedGroup<'a>> {
    enum OccSlot<'b> {
        Single(CloneOccurrence<'b>),
        Many(Vec<CloneOccurrence<'b>>),
    }

    let mut by_key: BTreeMap<(&'a str, &'a str), OccSlot<'a>> = BTreeMap::new();
    for &(path, fragments) in files {
        for frag in fragments {
            if frag.tokens < config.warn_tokens || frag.lines < config.warn_lines {
                continue;
            }
            let occ = CloneOccurrence {
                path,
                fragment: frag,
            };
            match by_key.entry((frag.language.as_str(), frag.digest.as_str())) {
                Entry::Vacant(slot) => {
                    slot.insert(OccSlot::Single(occ));
                }
                Entry::Occupied(mut slot) => match slot.get_mut() {
                    OccSlot::Single(first) => {
                        let first_occ = *first;
                        *slot.get_mut() = OccSlot::Many(vec![first_occ, occ]);
                    }
                    OccSlot::Many(list) => list.push(occ),
                },
            }
        }
    }

    let mut groups = Vec::new();
    for ((lang, digest), slot) in by_key {
        let OccSlot::Many(occs) = slot else {
            continue;
        };
        let non_overlapping = drop_overlapping(occs);
        if non_overlapping.len() < config.warn_occurrences {
            continue;
        }
        let max_tokens = non_overlapping
            .iter()
            .map(|o| o.fragment.tokens)
            .max()
            .unwrap_or(0);
        let max_lines = non_overlapping
            .iter()
            .map(|o| o.fragment.lines)
            .max()
            .unwrap_or(0);
        let short_hash = digest.get(..digest.len().min(16)).unwrap_or(digest);
        groups.push(DetectedGroup {
            identity: CloneIdentity::new(format!("{lang}:{short_hash}"), 1),
            tokens: max_tokens,
            lines: max_lines,
            occurrences: non_overlapping,
        });
    }

    groups.sort_unstable_by(|a, b| {
        b.tokens
            .cmp(&a.tokens)
            .then_with(|| b.lines.cmp(&a.lines))
            .then_with(|| b.occurrences.len().cmp(&a.occurrences.len()))
            .then_with(|| a.identity.fingerprint.cmp(&b.identity.fingerprint))
    });

    let mut accepted: Vec<DetectedGroup<'a>> = Vec::new();
    let mut covered_by_file: BTreeMap<&'a str, Vec<(usize, usize)>> = BTreeMap::new();
    accept_non_overlapping(groups, config, &mut covered_by_file, &mut accepted);

    // Tier 2: gapped sibling chains on uncovered blocks.
    let tier2 = detect_tier2_gapped(files, config, &covered_by_file);
    accept_non_overlapping(tier2, config, &mut covered_by_file, &mut accepted);

    // Tier 3: near-miss and reordered units on remaining uncovered blocks.
    let tier3 = detect_tier3_near_miss(files, config, &covered_by_file);
    accept_non_overlapping(tier3, config, &mut covered_by_file, &mut accepted);

    accepted
}

fn accept_non_overlapping<'a>(
    candidates: Vec<DetectedGroup<'a>>,
    config: &DuplicateConfig,
    covered_by_file: &mut BTreeMap<&'a str, Vec<(usize, usize)>>,
    accepted: &mut Vec<DetectedGroup<'a>>,
) {
    for mut candidate in candidates {
        candidate.occurrences.retain(|occ| {
            covered_by_file.get(occ.path).is_none_or(|spans| {
                !overlaps_any(
                    occ.fragment.span.byte_start,
                    occ.fragment.span.byte_end,
                    spans,
                )
            })
        });
        candidate.occurrences = drop_overlapping(candidate.occurrences);
        if candidate.occurrences.len() < config.warn_occurrences {
            continue;
        }
        candidate.tokens = candidate
            .occurrences
            .iter()
            .map(|o| o.fragment.tokens)
            .max()
            .unwrap_or(0);
        candidate.lines = candidate
            .occurrences
            .iter()
            .map(|o| o.fragment.lines)
            .max()
            .unwrap_or(0);
        for occ in &candidate.occurrences {
            covered_by_file
                .entry(occ.path)
                .or_default()
                .push((occ.fragment.span.byte_start, occ.fragment.span.byte_end));
        }
        accepted.push(candidate);
    }
}

pub(crate) fn drop_overlapping(mut occs: Vec<CloneOccurrence<'_>>) -> Vec<CloneOccurrence<'_>> {
    // Select maximal non-overlapping spans per file (largest span first,
    // tie-breaking by earliest byte offset) before restoring path/start order.
    occs.sort_unstable_by(|a, b| {
        let len_a = a
            .fragment
            .span
            .byte_end
            .saturating_sub(a.fragment.span.byte_start);
        let len_b = b
            .fragment
            .span
            .byte_end
            .saturating_sub(b.fragment.span.byte_start);
        a.path
            .cmp(b.path)
            .then_with(|| len_b.cmp(&len_a))
            .then_with(|| a.fragment.span.byte_start.cmp(&b.fragment.span.byte_start))
    });
    let mut kept: Vec<CloneOccurrence<'_>> = Vec::with_capacity(occs.len());
    let mut kept_spans_for_file: Vec<(usize, usize)> = Vec::new();
    let mut current_path: Option<&str> = None;
    for occ in occs {
        if current_path != Some(occ.path) {
            kept_spans_for_file.clear();
            current_path = Some(occ.path);
        }
        let start = occ.fragment.span.byte_start;
        let end = occ.fragment.span.byte_end;
        if !overlaps_any(start, end, &kept_spans_for_file) {
            kept_spans_for_file.push((start, end));
            kept.push(occ);
        }
    }
    kept.sort_unstable_by(|a, b| {
        a.path
            .cmp(b.path)
            .then_with(|| a.fragment.span.byte_start.cmp(&b.fragment.span.byte_start))
            .then_with(|| b.fragment.span.byte_end.cmp(&a.fragment.span.byte_end))
    });
    kept
}

fn overlaps_any(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|&(acc_start, acc_end)| start < acc_end && acc_start < end)
}

fn emit_diagnostics(
    groups: &[DetectedGroup<'_>],
    config: &DuplicateConfig,
    baseline: &BTreeMap<String, usize>,
    fan_in_by_symbol: &BTreeMap<String, usize>,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut seen_baseline = BTreeSet::new();

    for group in groups {
        let count = group.occurrences.len();
        let is_error = count >= config.error_occurrences
            || group.tokens >= config.error_tokens
            || group.lines >= config.error_lines;
        let canonical_idx = rank_canonical_copy(
            &group.occurrences,
            &config.canonical_weights,
            fan_in_by_symbol,
        );

        if let Some(&cap) = baseline.get(&group.identity.fingerprint) {
            seen_baseline.insert(group.identity.fingerprint.as_str());
            if count == cap {
                continue;
            }
            if count < cap {
                out.push(baseline_diag(format!(
                    "loose duplicate baseline cap for {} (baseline {cap}, actual {count}); tighten to {count}",
                    group.identity.fingerprint
                )));
                continue;
            }
            emit_group_occurrences(
                group,
                canonical_idx,
                Severity::Error,
                &format!(
                    "duplicate code block ({} lines, {} tokens, {count} copies) grew past baseline {cap}",
                    group.lines, group.tokens
                ),
                &mut out,
            );
            continue;
        }

        let severity = match (group.identity.tier, config.tier3_severity) {
            (3, Some(Severity::Off)) => continue,
            (3, Some(explicit)) => explicit,
            _ if is_error => Severity::Error,
            _ => Severity::Warn,
        };
        let tier_label = match group.identity.tier {
            2 => "gapped duplicate code block",
            3 => "near-miss duplicate code block",
            _ => "duplicate code block",
        };
        let message = format!(
            "{tier_label} ({} lines, {} tokens, {count} copies); extract a shared helper",
            group.lines, group.tokens
        );
        emit_group_occurrences(group, canonical_idx, severity, &message, &mut out);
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
    group: &DetectedGroup<'_>,
    canonical_idx: usize,
    severity: Severity,
    message: &str,
    out: &mut Vec<Diagnostic>,
) {
    let canonical = group.occurrences.get(canonical_idx);
    for (idx, occ) in group.occurrences.iter().enumerate() {
        let mut peers = Vec::new();
        let mut related = Vec::new();
        for (other_idx, peer) in group.occurrences.iter().enumerate() {
            if other_idx == idx {
                continue;
            }
            peers.push(format!(
                "{}:{}..{}",
                peer.path, peer.fragment.span.line, peer.fragment.span.end_line
            ));
            let rel_msg = if other_idx == canonical_idx {
                format!(
                    "Canonical shared copy ({} lines, {} tokens)",
                    peer.fragment.lines, peer.fragment.tokens
                )
            } else {
                format!(
                    "Duplicate peer ({} lines, {} tokens)",
                    peer.fragment.lines, peer.fragment.tokens
                )
            };
            related.push(RelatedLocation {
                path: peer.path.to_owned(),
                span: peer.fragment.span,
                message: rel_msg,
            });
        }
        let canonical_hint = canonical.map_or_else(String::new, |best| {
            format!(
                "; canonical copy: {}:{}",
                best.path, best.fragment.span.line
            )
        });
        let note = Some(format!(
            "Also found at: {}{} (fingerprint {})",
            peers.join(", "),
            canonical_hint,
            group.identity.fingerprint
        ));
        out.push(Diagnostic {
            rule_id: DUPLICATES_RULE.to_owned(),
            path: occ.path.to_owned(),
            span: occ.fragment.span,
            severity,
            message: message.to_owned(),
            note,
            fix: None,
            related,
            rich_message: None,
            rich_note: None,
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
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}
