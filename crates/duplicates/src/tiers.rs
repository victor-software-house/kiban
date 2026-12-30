//! Tier-2 gap chains, Tier-3 near hits, and copy rank.
//!
//! Groups clone pairs into sets and drops noisy blocks first.

mod cluster;
mod gapped;
#[cfg(test)]
mod tests;

use std::{cmp::Ordering, collections::BTreeMap};

use kiban_core::cache::DuplicateFragment;

use self::cluster::{cluster_mst_edges, mix_lang_hash, overlaps_any, ratio_f64, spans_overlap};
pub(crate) use self::{cluster::rank_canonical_copy, gapped::detect_tier2_gapped};
use crate::{config::DuplicateConfig, index::CloneIdentity};

/// One site inside a clone group.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CloneOccurrence<'a> {
    pub(crate) path: &'a str,
    pub(crate) fragment: &'a DuplicateFragment,
}

/// One clone group from Tier 1, Tier 2, or Tier 3.
#[derive(Debug, Clone)]
pub(crate) struct DetectedGroup<'a> {
    pub(crate) identity: CloneIdentity,
    pub(crate) tokens: usize,
    pub(crate) lines: usize,
    pub(crate) occurrences: Vec<CloneOccurrence<'a>>,
}

/// Triage result for a Tier-3 pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriageVerdict {
    /// Above the high cutoff.
    Clone,
    /// Below the low cutoff.
    NonClone,
    /// Needs a shape check.
    Uncertain,
}

/// Maps `similarity` to a triage result.
#[must_use]
pub fn classify_triage(similarity: f64, band: (f64, f64)) -> TriageVerdict {
    let (low, high) = band;
    if similarity >= high {
        TriageVerdict::Clone
    } else if similarity < low {
        TriageVerdict::NonClone
    } else {
        TriageVerdict::Uncertain
    }
}

fn collect_tier3_units<'a>(
    files: &[(&'a str, &'a [DuplicateFragment])],
    config: &DuplicateConfig,
    covered_by_file: &BTreeMap<&'a str, Vec<(usize, usize)>>,
) -> Vec<(&'a str, &'a DuplicateFragment)> {
    if !config.tier3_enabled {
        return Vec::new();
    }
    let mut units: Vec<(&'a str, &'a DuplicateFragment)> = Vec::new();
    for &(path, frags) in files {
        for frag in frags {
            if frag.subtree_hashes.len() < 4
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
            if is_boilerplate_unit(&frag.subtree_hashes, config) {
                continue;
            }
            units.push((path, frag));
        }
    }
    units
}

/// Finds Tier-3 near-miss clones using prefix filters and a maximum spanning
/// tree (MST) pass.
#[must_use]
#[optimize(speed)]
pub(crate) fn detect_tier3_near_miss<'a>(
    files: &[(&'a str, &'a [DuplicateFragment])],
    config: &DuplicateConfig,
    covered_by_file: &BTreeMap<&'a str, Vec<(usize, usize)>>,
) -> Vec<DetectedGroup<'a>> {
    let units = collect_tier3_units(files, config, covered_by_file);
    if units.len() < 2 {
        return Vec::new();
    }

    // Compute document frequencies via sorted `(lang_hash, unit_idx)` runs.
    let mut doc_entries: Vec<(u64, usize)> = Vec::new();
    for (idx, &(_, frag)) in units.iter().enumerate() {
        for &h in &frag.subtree_hashes {
            doc_entries.push((mix_lang_hash(&frag.language, h), idx));
        }
    }
    doc_entries.sort_unstable();
    doc_entries.dedup();
    let mut doc_freq: Vec<(u64, usize)> = Vec::new();
    let mut pos = 0usize;
    while pos < doc_entries.len() {
        let Some(&(k, _)) = doc_entries.get(pos) else {
            break;
        };
        let mut end = pos + 1;
        while doc_entries.get(end).is_some_and(|&(other, _)| other == k) {
            end += 1;
        }
        doc_freq.push((k, end - pos));
        pos = end;
    }

    let mut ordered_units: Vec<Vec<u64>> = Vec::with_capacity(units.len());
    for &(_, frag) in &units {
        let mut sorted: Vec<u64> = frag
            .subtree_hashes
            .iter()
            .map(|&h| mix_lang_hash(&frag.language, h))
            .collect();
        sorted.sort_unstable_by(|a, b| {
            let fa = lookup_freq(&doc_freq, *a);
            let fb = lookup_freq(&doc_freq, *b);
            fa.cmp(&fb).then_with(|| a.cmp(b))
        });
        ordered_units.push(sorted);
    }

    let min_sim = if config.tier3_min_sim > config.uncertain_band.1 {
        config.tier3_min_sim
    } else {
        config.uncertain_band.0
    };
    let edges = match_tier3_candidates(&units, &ordered_units, min_sim, config);
    cluster_mst_edges(&units, edges, 3, config)
}

#[optimize(speed)]
fn match_tier3_candidates<'a>(
    units: &[(&'a str, &'a DuplicateFragment)],
    ordered_units: &[Vec<u64>],
    threshold: f64,
    config: &DuplicateConfig,
) -> Vec<(usize, usize, f64)> {
    // Index only the pigeonhole prefix: `len - ceil(t * len) + 1`.
    let mut inverted: Vec<(u64, usize, usize)> = Vec::new();
    for (unit_idx, sorted) in ordered_units.iter().enumerate() {
        let min_overlap = ceil_mul(threshold, sorted.len());
        let prefix_len = sorted.len().saturating_sub(min_overlap) + 1;
        let mut prev_tok: Option<u64> = None;
        for (pos, &tok) in sorted.iter().take(prefix_len).enumerate() {
            if prev_tok != Some(tok) {
                inverted.push((tok, unit_idx, pos));
                prev_tok = Some(tok);
            }
        }
    }
    inverted.sort_unstable();

    let mut candidate_pairs: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    while pos < inverted.len() {
        let Some(&(tok, _, _)) = inverted.get(pos) else {
            break;
        };
        let mut end = pos + 1;
        while inverted.get(end).is_some_and(|&(t, _, _)| t == tok) {
            end += 1;
        }
        let bucket = inverted.get(pos..end).unwrap_or(&[]);
        if bucket.len() >= 2 && bucket.len() <= config.max_bucket_size {
            for (a_pos, &(_, q_idx, q_pos)) in bucket.iter().enumerate() {
                let q_len = ordered_units.get(q_idx).map_or(0, Vec::len);
                let rem_q = q_len.saturating_sub(q_pos);
                for &(_, c_idx, c_pos) in bucket.get(a_pos + 1..).unwrap_or(&[]) {
                    if c_idx == q_idx {
                        continue;
                    }
                    let c_len = ordered_units.get(c_idx).map_or(0, Vec::len);
                    let ct = ceil_mul(threshold, q_len.max(c_len));
                    let rem_c = c_len.saturating_sub(c_pos);
                    if rem_q.min(rem_c) >= ct {
                        candidate_pairs.push((q_idx.min(c_idx), q_idx.max(c_idx)));
                    }
                }
            }
        }
        pos = end;
    }
    candidate_pairs.sort_unstable();
    candidate_pairs.dedup();

    let mut edges: Vec<(usize, usize, f64)> = Vec::new();
    for (q_idx, c_idx) in candidate_pairs {
        let (Some(&(q_path, q_frag)), Some(&(c_path, c_frag))) =
            (units.get(q_idx), units.get(c_idx))
        else {
            continue;
        };
        if q_frag.language != c_frag.language {
            continue;
        }
        if q_path == c_path
            && spans_overlap(
                q_frag.span.byte_start,
                q_frag.span.byte_end,
                c_frag.span.byte_start,
                c_frag.span.byte_end,
            )
        {
            continue;
        }
        let (Some(q_toks), Some(c_toks)) = (ordered_units.get(q_idx), ordered_units.get(c_idx))
        else {
            continue;
        };
        let sim = multiset_overlap_sim(q_toks, c_toks);
        if sim < threshold {
            continue;
        }
        let accepted = match classify_triage(sim, config.uncertain_band) {
            TriageVerdict::Clone => true,
            TriageVerdict::NonClone => false,
            TriageVerdict::Uncertain => ast_feature_verify(q_frag, c_frag),
        };
        if accepted {
            edges.push((q_idx, c_idx, sim));
        }
    }
    edges
}

/// Drops noisy repeat blocks using `rnr_min` and z-score checks.
#[must_use]
pub fn is_boilerplate_unit(hashes: &[u64], config: &DuplicateConfig) -> bool {
    if hashes.is_empty() {
        return true;
    }
    let mut counts = hash_run_counts(hashes);
    let rnr = ratio_f64(counts.len(), hashes.len());
    rnr < config.rnr_min
        || (counts.len() >= 4
            && config.boilerplate_z_max > 0.0
            && rnr < (config.rnr_min * 1.5).min(0.6)
            && is_z_score_outlier(&mut counts, config.boilerplate_z_max))
}

fn hash_run_counts(hashes: &[u64]) -> Vec<f64> {
    let mut sorted = hashes.to_vec();
    sorted.sort_unstable();
    let mut counts = Vec::new();
    let mut idx = 0usize;
    while idx < sorted.len() {
        let val = sorted.get(idx).copied();
        let mut end = idx + 1;
        while sorted.get(end).copied() == val {
            end += 1;
        }
        counts.push(f64::from(u32::try_from(end - idx).unwrap_or(u32::MAX)));
        idx = end;
    }
    counts
}

fn is_z_score_outlier(counts: &mut [f64], z_max: f64) -> bool {
    counts.sort_unstable_by(f64::total_cmp);
    let max_c = counts.last().copied().unwrap_or(0.0);
    let trimmed = counts
        .get(..counts.len().saturating_sub(1))
        .unwrap_or(counts);
    let n = f64::from(u32::try_from(trimmed.len()).unwrap_or(1));
    let mean = trimmed.iter().sum::<f64>() / n;
    let var = trimmed
        .iter()
        .map(|v| {
            let d = v - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    let std_dev = var.sqrt();
    std_dev > f64::EPSILON && (max_c - mean) / std_dev > z_max
}

fn ast_feature_verify(a: &DuplicateFragment, b: &DuplicateFragment) -> bool {
    let line_ratio = ratio_f64(a.lines.min(b.lines), a.lines.max(b.lines));
    let tok_ratio = ratio_f64(a.tokens.min(b.tokens), a.tokens.max(b.tokens));
    let shape_bonus = a.ast_shape != 0 && a.ast_shape == b.ast_shape;
    line_ratio >= 0.55 && tok_ratio >= 0.60 && (shape_bonus || tok_ratio >= 0.72)
}

#[optimize(speed)]
fn multiset_overlap_sim(a: &[u64], b: &[u64]) -> f64 {
    let mut sa = a.to_vec();
    let mut sb = b.to_vec();
    sa.sort_unstable();
    sb.sort_unstable();
    let mut i = 0usize;
    let mut j = 0usize;
    let mut overlap = 0usize;
    while let (Some(&va), Some(&vb)) = (sa.get(i), sb.get(j)) {
        match va.cmp(&vb) {
            Ordering::Equal => {
                overlap += 1;
                i += 1;
                j += 1;
            }
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
        }
    }
    ratio_f64(overlap, a.len().max(b.len()))
}

fn lookup_freq(doc_freq: &[(u64, usize)], key: u64) -> usize {
    doc_freq
        .binary_search_by_key(&key, |&(k, _)| k)
        .ok()
        .and_then(|idx| doc_freq.get(idx).map(|&(_, freq)| freq))
        .unwrap_or(usize::MAX)
}

fn ceil_mul(ratio: f64, len: usize) -> usize {
    let n = f64::from(u32::try_from(len).unwrap_or(u32::MAX));
    let raw = (ratio * n).ceil();
    if !raw.is_finite() || raw <= 0.0 {
        return 0;
    }
    let clamped = raw.min(f64::from(u32::MAX));
    let bits = clamped.to_bits();
    let exp = usize::try_from(((bits >> 52) & 0x7ff).saturating_sub(1023)).unwrap_or(0);
    let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
    usize::try_from(mantissa >> (52usize.saturating_sub(exp))).unwrap_or(len)
}
