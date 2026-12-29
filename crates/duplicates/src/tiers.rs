//! Tier-2 gap chains, Tier-3 near hits, and copy rank.
//!
//! Groups clone pairs into sets and drops noisy blocks first.

#[cfg(test)]
mod tests;

use std::{cmp::Ordering, collections::BTreeMap};

use blake3::Hasher;
use kiban_core::cache::DuplicateFragment;

use crate::{
    config::{CanonicalWeights, DuplicateConfig},
    index::drop_overlapping,
};

/// One site inside a clone group.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CloneOccurrence<'a> {
    pub(crate) path: &'a str,
    pub(crate) fragment: &'a DuplicateFragment,
}

/// One clone group from Tier 1, Tier 2, or Tier 3.
#[derive(Debug, Clone)]
pub(crate) struct DetectedGroup<'a> {
    pub(crate) fingerprint: String,
    pub(crate) tier: u8,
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
            && let Some(sim) = gapped_chain_similarity(
                &frag_i.stmt_hashes,
                &frag_j.stmt_hashes,
                frag_i.lines,
                frag_j.lines,
                config,
            )
        {
            edges.push((i, j, sim));
        }
        p_idx = p_end;
    }

    cluster_mst_edges(&units, edges, 2, config)
}

/// Checks if two statement hash lists align across bounded gaps.
/// Returns their similarity ratio when valid.
fn gapped_chain_similarity(
    a: &[u64],
    b: &[u64],
    lines_a: usize,
    lines_b: usize,
    config: &DuplicateConfig,
) -> Option<f64> {
    let line_diff = lines_a.abs_diff(lines_b);
    if line_diff > config.max_gap_lines {
        return None;
    }

    let max_gap = config.max_gap_stmts;
    let mut i = 0usize;
    let mut j = 0usize;
    let mut matched = 0usize;
    let mut total_gaps = 0usize;

    while i < a.len() && j < b.len() {
        if a.get(i) == b.get(j) {
            matched += 1;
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
                break;
            }
            total_gaps += 1;
            i += 1;
            j += 1;
        }
        if total_gaps > max_gap {
            return None;
        }
    }
    total_gaps += (a.len().saturating_sub(i)) + (b.len().saturating_sub(j));
    (total_gaps > 0 && total_gaps <= max_gap)
        .then(|| ratio_f64(matched, a.len().max(b.len())))
        .filter(|&sim| sim >= config.min_gap_similarity)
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

    let threshold = config.tier3_min_sim.min(config.uncertain_band.0);
    let edges = match_tier3_candidates(&units, &ordered_units, threshold, config);
    cluster_mst_edges(&units, edges, 3, config)
}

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
        if sim < config.tier3_min_sim {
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

/// Groups pair edges with Union-Find in high-to-low score order.
fn cluster_mst_edges<'a>(
    units: &[(&'a str, &'a DuplicateFragment)],
    mut edges: Vec<(usize, usize, f64)>,
    tier: u8,
    config: &DuplicateConfig,
) -> Vec<DetectedGroup<'a>> {
    if edges.is_empty() {
        return Vec::new();
    }
    edges.sort_unstable_by(|a, b| b.2.total_cmp(&a.2));
    let mut parent: Vec<usize> = (0..units.len()).collect();
    let mut touched: Vec<bool> = vec![false; units.len()];

    for (u, v, _) in edges {
        let ru = uf_find(&parent, u);
        let rv = uf_find(&parent, v);
        if ru != rv {
            if let Some(slot) = parent.get_mut(rv) {
                *slot = ru;
            }
            if let Some(flag) = touched.get_mut(u) {
                *flag = true;
            }
            if let Some(flag) = touched.get_mut(v) {
                *flag = true;
            }
        }
    }

    let mut rooted: Vec<(usize, usize)> = touched
        .iter()
        .enumerate()
        .filter(|&(_, &seen)| seen)
        .map(|(node, _)| (uf_find(&parent, node), node))
        .collect();
    rooted.sort_unstable();

    let mut groups = Vec::new();
    let mut pos = 0usize;
    while pos < rooted.len() {
        let Some(&(root, _)) = rooted.get(pos) else {
            break;
        };
        let mut end = pos + 1;
        while rooted.get(end).is_some_and(|&(r, _)| r == root) {
            end += 1;
        }
        let members = rooted.get(pos..end).unwrap_or(&[]);
        pos = end;
        if members.len() < config.warn_occurrences {
            continue;
        }
        let mut occs = Vec::with_capacity(members.len());
        for &(_, idx) in members {
            let Some(&(path, frag)) = units.get(idx) else {
                continue;
            };
            occs.push(CloneOccurrence {
                path,
                fragment: frag,
            });
        }
        let occs = drop_overlapping(occs);
        if occs.len() < config.warn_occurrences {
            continue;
        }
        let mut lang = "";
        let mut hasher = Hasher::new();
        hasher.update(&[tier]);
        for occ in &occs {
            if lang.is_empty() {
                lang = occ.fragment.language.as_str();
            }
            hasher.update(occ.fragment.digest.as_bytes());
        }
        let max_tokens = occs.iter().map(|o| o.fragment.tokens).max().unwrap_or(0);
        let max_lines = occs.iter().map(|o| o.fragment.lines).max().unwrap_or(0);
        let hex = hasher.finalize().to_hex();
        let short = hex.as_str().get(..16).unwrap_or(hex.as_str());
        groups.push(DetectedGroup {
            fingerprint: format!("{lang}:t{tier}:{short}"),
            tier,
            tokens: max_tokens,
            lines: max_lines,
            occurrences: occs,
        });
    }
    groups
}

/// Picks the best shared copy using export flags, shared paths, and fan-in.
#[must_use]
pub(crate) fn rank_canonical_copy(
    occurrences: &[CloneOccurrence<'_>],
    weights: &CanonicalWeights,
    fan_in_by_symbol: &BTreeMap<String, usize>,
) -> usize {
    let mut best_idx = 0usize;
    let mut best_score = f64::NEG_INFINITY;
    for (idx, occ) in occurrences.iter().enumerate() {
        let mut score = 0.0;
        if occ.fragment.is_exported {
            score += weights.exported;
        }
        if is_shared_module_path(occ.path, &weights.shared_paths) {
            score += weights.shared_module;
        }
        if let Some(scope) = occ.fragment.scope.as_deref()
            && let Some(&callers) = fan_in_by_symbol.get(scope)
        {
            let fan = f64::from(u32::try_from(callers).unwrap_or(u32::MAX));
            score = weights.fan_in.mul_add(fan.ln_1p(), score);
        }
        if score > best_score {
            best_score = score;
            best_idx = idx;
        }
    }
    best_idx
}

fn mix_lang_hash(lang: &str, h: u64) -> u64 {
    let mut acc = 0xcbf2_9ce4_8422_2325_u64;
    for &b in lang.as_bytes() {
        acc ^= u64::from(b);
        acc = acc.wrapping_mul(0x0100_0000_01b3);
    }
    acc ^ h.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

fn lookup_freq(doc_freq: &[(u64, usize)], key: u64) -> usize {
    doc_freq
        .binary_search_by_key(&key, |&(k, _)| k)
        .ok()
        .and_then(|idx| doc_freq.get(idx).map(|&(_, freq)| freq))
        .unwrap_or(usize::MAX)
}

fn is_shared_module_path(path: &str, shared_segments: &[String]) -> bool {
    path.split('/').any(|seg| {
        shared_segments
            .iter()
            .any(|needle| !needle.is_empty() && seg.contains(needle.as_str()))
    })
}

fn uf_find(parent: &[usize], mut x: usize) -> usize {
    while let Some(&p) = parent.get(x) {
        if p == x {
            break;
        }
        x = p;
    }
    x
}

fn ceil_mul(ratio: f64, len: usize) -> usize {
    let n = f64::from(u32::try_from(len).unwrap_or(u32::MAX));
    let raw = (ratio * n).ceil();
    if raw <= 0.0 {
        0
    } else {
        let clamped = raw.min(f64::from(u32::MAX));
        format!("{clamped:.0}").parse::<usize>().unwrap_or(len)
    }
}

fn ratio_f64(num: usize, den: usize) -> f64 {
    if den == 0 {
        return 0.0;
    }
    let a = f64::from(u32::try_from(num).unwrap_or(u32::MAX));
    let b = f64::from(u32::try_from(den).unwrap_or(u32::MAX));
    a / b
}

fn overlaps_any(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| spans_overlap(start, end, s, e))
}

const fn spans_overlap(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    a_start < b_end && b_start < a_end
}
