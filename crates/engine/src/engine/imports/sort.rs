//! Sort order scores and comparators for import sorting.

use std::{cmp::Ordering, collections::BTreeMap};

use kiban_core::plan::{ImportComparator, ImportSortMode, OrganizeImportsConfig};

const TIE_EPSILON: f64 = 1e-12;

/// Sort order report for one file.
#[derive(Debug, Clone, PartialEq)]
pub struct SortDetectionReport {
    /// Sort order picked for the file.
    pub chosen: ImportComparator,
    /// Top pair score seen across all four orders.
    pub top_score: f64,
    /// True if `top_score` missed `min_sort_confidence` and fell back.
    pub used_fallback: bool,
    /// Pair-weighted scores for each sort order.
    pub scores: BTreeMap<ImportComparator, f64>,
}

/// Compares two import paths using `comparator`.
#[must_use]
pub fn compare_paths(a: &str, b: &str, comparator: ImportComparator) -> Ordering {
    match comparator {
        ImportComparator::LexSensitive => a.cmp(b),
        ImportComparator::LexInsensitive => compare_ascii_case_insensitive(a, b),
        ImportComparator::Natural => compare_natural(a, b),
        ImportComparator::PathDepth => path_depth(a)
            .cmp(&path_depth(b))
            .then_with(|| compare_ascii_case_insensitive(a, b)),
    }
}

/// Counts `(inversions, max_pairs)` for `keys` under `comparator`.
///
/// Returns `None` if fewer than two keys exist.
#[must_use]
pub fn count_inversions(keys: &[&str], comparator: ImportComparator) -> Option<(usize, usize)> {
    let n = keys.len();
    if n < 2 {
        return None;
    }
    let max_pairs = n * (n - 1) / 2;
    let mut inversions = 0usize;
    for (idx, &left) in keys.iter().enumerate() {
        for &right in keys.get(idx + 1..).unwrap_or(&[]) {
            if compare_paths(left, right, comparator) == Ordering::Greater {
                inversions += 1;
            }
        }
    }
    Some((inversions, max_pairs))
}

/// Scores all four sort orders on `segments` and picks the winner.
///
/// Falls back to `config.default_sort_mode` below `config.min_sort_confidence`.
#[must_use]
pub fn detect_sort_comparator(
    segments: &[Vec<&str>],
    config: &OrganizeImportsConfig,
) -> SortDetectionReport {
    let mut scores = BTreeMap::new();
    let mut total_pairs_any = 0usize;

    for comparator in ImportComparator::ALL {
        let mut total_inv = 0usize;
        let mut total_pairs = 0usize;
        for segment in segments {
            if let Some((inv, pairs)) = count_inversions(segment, comparator) {
                total_inv += inv;
                total_pairs += pairs;
            }
        }
        total_pairs_any = total_pairs_any.max(total_pairs);
        let score = if total_pairs == 0 {
            0.0
        } else {
            let inv_f = f64::from(u32::try_from(total_inv).unwrap_or(u32::MAX));
            let pairs_f = f64::from(u32::try_from(total_pairs).unwrap_or(u32::MAX));
            (1.0 - (inv_f / pairs_f)).clamp(0.0, 1.0)
        };
        scores.insert(comparator, score);
    }

    let mut ranked: Vec<(ImportComparator, f64)> =
        scores.iter().map(|(&cmp, &sc)| (cmp, sc)).collect();
    ranked.sort_by(|&(cmp_a, sc_a), &(cmp_b, sc_b)| {
        let diff = (sc_a - sc_b).abs();
        if diff <= TIE_EPSILON {
            tiebreak_rank(&config.auto_sort_tiebreak, cmp_a)
                .cmp(&tiebreak_rank(&config.auto_sort_tiebreak, cmp_b))
                .then_with(|| cmp_a.cmp(&cmp_b))
        } else {
            sc_b.total_cmp(&sc_a)
        }
    });

    let (top_cmp, top_score) = ranked
        .first()
        .copied()
        .unwrap_or((config.default_sort_mode, 0.0));
    let meets_floor = total_pairs_any > 0 && top_score + TIE_EPSILON >= config.min_sort_confidence;
    let (chosen, used_fallback) =
        if meets_floor { (top_cmp, false) } else { (config.default_sort_mode, true) };

    SortDetectionReport {
        chosen,
        top_score,
        used_fallback,
        scores,
    }
}

/// Picks the sort order for one file from `config.sort_mode`.
///
/// Returns `None` when `config.sort_mode` is [`ImportSortMode::None`].
#[must_use]
pub(super) fn resolve_file_comparator(
    segments: &[Vec<&str>],
    config: &OrganizeImportsConfig,
) -> Option<SortDetectionReport> {
    match config.sort_mode {
        ImportSortMode::None => None,
        ImportSortMode::Auto => Some(detect_sort_comparator(segments, config)),
        ImportSortMode::LexSensitive => Some(fixed_report(ImportComparator::LexSensitive)),
        ImportSortMode::LexInsensitive => Some(fixed_report(ImportComparator::LexInsensitive)),
        ImportSortMode::Natural => Some(fixed_report(ImportComparator::Natural)),
        ImportSortMode::PathDepth => Some(fixed_report(ImportComparator::PathDepth)),
    }
}

fn fixed_report(chosen: ImportComparator) -> SortDetectionReport {
    SortDetectionReport {
        chosen,
        top_score: 1.0,
        used_fallback: false,
        scores: BTreeMap::new(),
    }
}

fn tiebreak_rank(order: &[ImportComparator], target: ImportComparator) -> usize {
    order
        .iter()
        .position(|&cmp| cmp == target)
        .unwrap_or(order.len())
}

fn compare_ascii_case_insensitive(a: &str, b: &str) -> Ordering {
    for (ca, cb) in a.chars().zip(b.chars()) {
        let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NaturalChunk<'a> {
    Digits(&'a str),
    Text(&'a str),
}

fn next_natural_chunk(input: &str) -> Option<(NaturalChunk<'_>, &str)> {
    let first = input.chars().next()?;
    let is_digit = first.is_ascii_digit();
    let split_at = input
        .char_indices()
        .find(|&(_, ch)| ch.is_ascii_digit() != is_digit)
        .map_or(input.len(), |(idx, _)| idx);
    let head = input.get(..split_at)?;
    let tail = input.get(split_at..).unwrap_or("");
    let chunk = if is_digit { NaturalChunk::Digits(head) } else { NaturalChunk::Text(head) };
    Some((chunk, tail))
}

fn compare_digit_runs(a: &str, b: &str) -> Ordering {
    let trimmed_a = a.trim_start_matches('0');
    let trimmed_b = b.trim_start_matches('0');
    trimmed_a
        .len()
        .cmp(&trimmed_b.len())
        .then_with(|| trimmed_a.cmp(trimmed_b))
        .then_with(|| a.len().cmp(&b.len()))
}

fn compare_natural(a: &str, b: &str) -> Ordering {
    let mut rem_a = a;
    let mut rem_b = b;
    loop {
        match (next_natural_chunk(rem_a), next_natural_chunk(rem_b)) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some((ca, next_a)), Some((cb, next_b))) => {
                let ord = match (ca, cb) {
                    (NaturalChunk::Digits(da), NaturalChunk::Digits(db)) => {
                        compare_digit_runs(da, db)
                    }
                    (NaturalChunk::Text(ta), NaturalChunk::Text(tb)) => {
                        compare_ascii_case_insensitive(ta, tb)
                    }
                    (NaturalChunk::Digits(da), NaturalChunk::Text(tb)) => {
                        compare_ascii_case_insensitive(da, tb)
                    }
                    (NaturalChunk::Text(ta), NaturalChunk::Digits(db)) => {
                        compare_ascii_case_insensitive(ta, db)
                    }
                };
                if ord != Ordering::Equal {
                    return ord;
                }
                rem_a = next_a;
                rem_b = next_b;
            }
        }
    }
}

fn path_depth(specifier: &str) -> usize {
    let normalized = specifier.trim();
    if normalized.contains("::") {
        return normalized.split("::").filter(|seg| !seg.is_empty()).count();
    }
    let cleaned = normalized.strip_prefix("./").unwrap_or(normalized);
    cleaned
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .count()
}
