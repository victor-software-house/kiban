//! Maximum spanning tree (MST) groups, copy rank, and Tier-2 or Tier-3
//! helpers.

use std::collections::BTreeMap;

use blake3::Hasher;
use kiban_core::cache::DuplicateFragment;

use super::{CloneOccurrence, DetectedGroup};
use crate::{
    config::{CanonicalWeights, DuplicateConfig},
    index::{CloneIdentity, drop_overlapping},
};

/// Groups pair edges with Union-Find in high-to-low score order.
pub(super) fn cluster_mst_edges<'a>(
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
        if let Some(group) = build_cluster_group(units, members, tier, config) {
            groups.push(group);
        }
    }
    groups
}

fn build_cluster_group<'a>(
    units: &[(&'a str, &'a DuplicateFragment)],
    members: &[(usize, usize)],
    tier: u8,
    config: &DuplicateConfig,
) -> Option<DetectedGroup<'a>> {
    if members.len() < config.warn_occurrences {
        return None;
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
    (occs.len() >= config.warn_occurrences).then(|| {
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
        DetectedGroup {
            identity: CloneIdentity::new(format!("{lang}:t{tier}:{short}"), tier),
            tokens: max_tokens,
            lines: max_lines,
            occurrences: occs,
        }
    })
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

pub(super) fn mix_lang_hash(lang: &str, h: u64) -> u64 {
    let mut acc = 0xcbf2_9ce4_8422_2325_u64;
    for &b in lang.as_bytes() {
        acc ^= u64::from(b);
        acc = acc.wrapping_mul(0x0100_0000_01b3);
    }
    acc ^ h.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

pub(super) fn ratio_f64(num: usize, den: usize) -> f64 {
    if den == 0 {
        return 0.0;
    }
    let a = f64::from(u32::try_from(num).unwrap_or(u32::MAX));
    let b = f64::from(u32::try_from(den).unwrap_or(u32::MAX));
    a / b
}

pub(super) fn overlaps_any(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| spans_overlap(start, end, s, e))
}

pub(super) const fn spans_overlap(
    a_start: usize,
    a_end: usize,
    b_start: usize,
    b_end: usize,
) -> bool {
    a_start < b_end && b_start < a_end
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
