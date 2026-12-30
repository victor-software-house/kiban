//! Matches gapped block chains by token weight.

use std::collections::BTreeMap;

use kiban_core::cache::DuplicateFragment;

use super::{
    DetectedGroup,
    cluster::{cluster_mst_edges, mix_lang_hash, overlaps_any, ratio_f64, spans_overlap},
};
use crate::config::DuplicateConfig;

fn collect_tier2_units<'a>(
    files: &[(&'a str, &'a [DuplicateFragment])],
    config: &DuplicateConfig,
    covered_by_file: &BTreeMap<&'a str, Vec<(usize, usize)>>,
) -> Vec<(&'a str, &'a DuplicateFragment)> {
    if config.max_gap_stmts == 0 {
        return Vec::new();
    }
    let mut units: Vec<(&'a str, &'a DuplicateFragment)> = Vec::new();
    for &(path, frags) in files {
        for frag in frags {
            if frag.stmt_hashes.len() < 3
                || frag.tokens < config.warn_tokens
                || frag.lines < config.warn_lines
            {
                continue;
            }
            if covered_by_file
                .get(path)
                .is_some_and(|spans| overlaps_any(frag.span.byte_start, frag.span.byte_end, spans))
            {
                continue;
            }
            units.push((path, frag));
        }
    }
    units
}

/// Finds Tier-2 gap chains from statement hashes, skipping Tier-1 hits.
#[must_use]
#[optimize(speed)]
pub(crate) fn detect_tier2_gapped<'a>(
    files: &[(&'a str, &'a [DuplicateFragment])],
    config: &DuplicateConfig,
    covered_by_file: &BTreeMap<&'a str, Vec<(usize, usize)>>,
) -> Vec<DetectedGroup<'a>> {
    let units = collect_tier2_units(files, config, covered_by_file);
    if units.len() < 2 {
        return Vec::new();
    }

    // Build sorted inverted postings `(lang_hash, unit_idx)` with dedup.
    let mut postings: Vec<(u64, usize)> = Vec::new();
    for (idx, (_, frag)) in units.iter().enumerate() {
        for &h in &frag.stmt_hashes {
            postings.push((mix_lang_hash(&frag.language, h), idx));
        }
    }
    postings.sort_unstable();
    postings.dedup();

    // Collect candidate pairs sharing >= 2 distinct statement hashes.
    let mut pair_hits: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    while pos < postings.len() {
        let Some(&(key, _)) = postings.get(pos) else {
            break;
        };
        let mut end = pos + 1;
        while postings.get(end).is_some_and(|&(k, _)| k == key) {
            end += 1;
        }
        let bucket = postings.get(pos..end).unwrap_or(&[]);
        if bucket.len() >= 2 && bucket.len() <= config.max_bucket_size {
            for (a_pos, &(_, i)) in bucket.iter().enumerate() {
                for &(_, j) in bucket.get(a_pos + 1..).unwrap_or(&[]) {
                    pair_hits.push((i, j));
                }
            }
        }
        pos = end;
    }
    pair_hits.sort_unstable();

    let mut edges: Vec<(usize, usize, f64)> = Vec::new();
    let mut p_idx = 0usize;
    while p_idx < pair_hits.len() {
        let Some(&(i, j)) = pair_hits.get(p_idx) else {
            break;
        };
        let mut p_end = p_idx + 1;
        while pair_hits.get(p_end) == Some(&(i, j)) {
            p_end += 1;
        }
        if p_end - p_idx >= 2
            && let (Some((path_i, frag_i)), Some((path_j, frag_j))) = (units.get(i), units.get(j))
            && frag_i.language == frag_j.language
            && (*path_i != *path_j
                || !spans_overlap(
                    frag_i.span.byte_start,
                    frag_i.span.byte_end,
                    frag_j.span.byte_start,
                    frag_j.span.byte_end,
                ))
            && let Some(sim) = gapped_chain_similarity(frag_i, frag_j, config)
        {
            edges.push((i, j, sim));
        }
        p_idx = p_end;
    }

    cluster_mst_edges(&units, edges, 2, config)
}

/// Checks if two hash lists match across bounded inner gaps. Both count and
/// token share must meet `min_gap_similarity`.
#[optimize(speed)]
fn gapped_chain_similarity(
    frag_a: &DuplicateFragment,
    frag_b: &DuplicateFragment,
    config: &DuplicateConfig,
) -> Option<f64> {
    let a = frag_a.stmt_hashes.as_slice();
    let b = frag_b.stmt_hashes.as_slice();
    let line_diff = frag_a.lines.abs_diff(frag_b.lines);
    if line_diff > config.max_gap_lines
        || a.len() < 2
        || b.len() < 2
        || a.first() != b.first()
        || a.last() != b.last()
    {
        return None;
    }

    let aligned_weights = (!frag_a.stmt_weights.is_empty()
        && !frag_b.stmt_weights.is_empty()
        && frag_a.stmt_weights.len() == a.len()
        && frag_b.stmt_weights.len() == b.len())
    .then_some((
        frag_a.stmt_weights.as_slice(),
        frag_b.stmt_weights.as_slice(),
    ));

    let max_gap = config.max_gap_stmts;
    let mut i = 0usize;
    let mut j = 0usize;
    let mut matched_stmts = 0usize;
    let mut matched_tokens = 0usize;
    let mut total_gaps = 0usize;

    while i < a.len() && j < b.len() && total_gaps <= max_gap {
        if a.get(i) == b.get(j) {
            matched_stmts += 1;
            if let Some((wa, wb)) = aligned_weights {
                let w_a = wa.get(i).copied().unwrap_or(0);
                let w_b = wb.get(j).copied().unwrap_or(0);
                matched_tokens += w_a.min(w_b);
            }
            i += 1;
            j += 1;
            continue;
        }
        let mut bridged = false;
        'search: for step in 1..=max_gap {
            if j + step < b.len() && a.get(i) == b.get(j + step) {
                total_gaps += step;
                j += step;
                bridged = true;
                break 'search;
            }
            if i + step < a.len() && a.get(i + step) == b.get(j) {
                total_gaps += step;
                i += step;
                bridged = true;
                break 'search;
            }
        }
        if !bridged {
            if total_gaps >= max_gap {
                total_gaps += 1;
                break;
            }
            total_gaps += 1;
            i += 1;
            j += 1;
        }
    }

    total_gaps += a.len().saturating_sub(i) + b.len().saturating_sub(j);
    let stmt_sim = ratio_f64(matched_stmts, a.len().max(b.len()));
    (total_gaps > 0 && total_gaps <= max_gap && stmt_sim >= config.min_gap_similarity)
        .then(|| match aligned_weights {
            Some((wa, wb)) => {
                let total_a: usize = wa.iter().sum();
                let total_b: usize = wb.iter().sum();
                let tok_sim = ratio_f64(matched_tokens, total_a.max(total_b));
                (matched_tokens >= config.warn_tokens && tok_sim >= config.min_gap_similarity)
                    .then_some(stmt_sim.min(tok_sim))
            }
            None => Some(stmt_sim),
        })
        .flatten()
}
