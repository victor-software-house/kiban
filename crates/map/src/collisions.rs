//! Finds cross-case symbol clashes from stems and bigrams.

mod scoring;
#[cfg(test)]
mod tests;

use std::{cmp::Ordering, collections::BTreeMap};

use kiban_index::{IndexConfig, IndexedSymbol, WorkspaceIndex};
use serde::Serialize;

use self::scoring::{
    count_non_stop_stems, estimate_arity, is_allowed_symbol, is_clash_eligible,
    is_distinctive_single_stem, is_stopword, score_symbol_pair,
};
use crate::{
    config::CollisionConfig,
    graph::{ReferenceGraph, file_module_key, is_test_path},
};

/// One existing symbol matching a preflight clash query.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SymbolClashCandidate {
    /// Repository-relative path where the symbol is defined.
    pub path: String,
    /// Indexed symbol declaration metadata.
    #[serde(flatten)]
    pub symbol: IndexedSymbol,
    /// Module or crate key owning this symbol.
    pub module: String,
    /// Number of distinct files calling this symbol.
    pub fan_in: usize,
    /// Blended clash similarity score in `[0.0, 1.0]`.
    pub score: f64,
    /// Shared normalized stems that triggered the match.
    pub shared_stems: Vec<String>,
}

/// One cross-module symbol clash pair discovered across the workspace.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SymbolClash {
    /// First symbol location.
    pub left_path: String,
    /// 1-based line of the first symbol.
    pub left_line: usize,
    /// Name of the first symbol.
    pub left_name: String,
    /// Second symbol location.
    pub right_path: String,
    /// 1-based line of the second symbol.
    pub right_line: usize,
    /// Name of the second symbol.
    pub right_name: String,
    /// Blended similarity score in `[0.0, 1.0]`.
    pub score: f64,
    /// Shared normalized stems.
    pub shared_stems: Vec<String>,
}

/// Splits `camelCase`, `PascalCase`, `snake_case`, `kebab-case`, and acronym
/// identifiers into lowercase alphanumeric stems.
#[must_use]
pub fn split_identifier_stems(ident: &str) -> Vec<String> {
    let bytes = ident.as_bytes();
    let mut stems = Vec::new();
    let mut start = 0usize;

    let mut idx = 0usize;
    while idx < bytes.len() {
        let ch = bytes.get(idx).copied().unwrap_or(b' ');
        if !ch.is_ascii_alphanumeric() {
            push_stem(bytes, start, idx, &mut stems);
            idx += 1;
            start = idx;
            continue;
        }
        if idx > start {
            let prev = bytes.get(idx - 1).copied().unwrap_or(b' ');
            let next = bytes.get(idx + 1).copied();
            let boundary = (prev.is_ascii_lowercase() && ch.is_ascii_uppercase())
                || (prev.is_ascii_digit() && ch.is_ascii_alphabetic())
                || (prev.is_ascii_uppercase()
                    && ch.is_ascii_uppercase()
                    && next.is_some_and(|n| n.is_ascii_lowercase()));
            if boundary {
                push_stem(bytes, start, idx, &mut stems);
                start = idx;
            }
        }
        idx += 1;
    }
    push_stem(bytes, start, bytes.len(), &mut stems);
    stems
}

fn push_stem(bytes: &[u8], start: usize, end: usize, out: &mut Vec<String>) {
    if start >= end {
        return;
    }
    if let Some(slice) = bytes.get(start..end)
        && let Ok(raw) = str::from_utf8(slice)
    {
        let lowered = raw.to_ascii_lowercase();
        if !lowered.is_empty() {
            out.push(lowered);
        }
    }
}

/// Normalizes an identifier by stripping configured affixes and returning
/// lowercase stems.
#[must_use]
pub fn normalized_stems(name: &str, config: &CollisionConfig) -> Vec<String> {
    let mut stems = split_identifier_stems(name);
    if stems.is_empty() {
        return stems;
    }

    // Strip configured affixes such as `is_` or `_file`.
    let mut changed = true;
    while changed && stems.len() > 1 {
        changed = false;
        for affix in &config.strip_affixes {
            if let Some(prefix) = affix.strip_suffix('_') {
                let p_low = prefix.to_ascii_lowercase();
                if stems.first().is_some_and(|first| first == &p_low) && stems.len() > 1 {
                    let _ = stems.remove(0);
                    changed = true;
                    break;
                }
            } else if let Some(suffix) = affix.strip_prefix('_') {
                let s_low = suffix.to_ascii_lowercase();
                if stems.last().is_some_and(|last| last == &s_low) && stems.len() > 1 {
                    let _ = stems.pop();
                    changed = true;
                    break;
                }
                if stems.len() >= 3
                    && let Some(pos) = stems.iter().position(|stem| stem == &s_low)
                {
                    let _ = stems.remove(pos);
                    changed = true;
                    break;
                }
            }
        }
    }

    stems
}

/// Finds existing workspace symbols clashing with a proposed `name` and
/// optional `signature`.
#[must_use]
pub fn find_clashes_for_query(
    index: &WorkspaceIndex,
    graph: &ReferenceGraph<'_>,
    query_name: &str,
    query_signature: Option<&str>,
    target_path: Option<&str>,
    config: &CollisionConfig,
    max_results: usize,
) -> Vec<SymbolClashCandidate> {
    let Some(query_stems) = (!is_allowed_symbol(query_name, config))
        .then(|| normalized_stems(query_name, config))
        .filter(|stems| {
            !stems.is_empty()
                && (count_non_stop_stems(stems, config) > 0 || query_signature.is_some())
        })
    else {
        return Vec::new();
    };

    let query_arity = query_signature.map(estimate_arity);
    let idx_cfg = IndexConfig::default();

    // Narrow candidate files using the six-layer SearchSlab when possible, plus
    // a fast stem check on stem tokens so cross-case queries never miss.
    let mut candidate_paths: Vec<&str> = Vec::new();
    for entry in index.entries() {
        if !config.include_tests && is_test_path(&entry.path) {
            continue;
        }
        let slab_hit = entry.slab.may_match_camel(query_name)
            || entry
                .slab
                .may_match_substring(query_name, idx_cfg.slab_config())
            || entry.slab.may_match_fuzzy(query_name, config.max_edits)
            || query_stems
                .iter()
                .any(|stem| stem.len() >= 3 && entry.slab.may_match_fuzzy(stem, 1));
        if slab_hit {
            candidate_paths.push(entry.path.as_str());
        }
    }

    let mut matches = Vec::new();
    for path in candidate_paths {
        let Some(entry) = index.get_by_path(path) else {
            continue;
        };
        for sym in &entry.symbols {
            if !is_clash_eligible(sym, config) {
                continue;
            }
            if target_path == Some(path) && sym.name == query_name {
                continue;
            }
            if let Some((score, shared)) =
                score_symbol_pair(query_name, &query_stems, query_arity, sym, config)
            {
                let fan_in = graph.caller_count_for(path, &sym.name);
                matches.push(SymbolClashCandidate {
                    path: path.to_owned(),
                    symbol: sym.clone(),
                    module: file_module_key(path),
                    fan_in,
                    score,
                    shared_stems: shared,
                });
            }
        }
    }

    matches.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| b.fan_in.cmp(&a.fan_in))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.symbol.line.cmp(&b.symbol.line))
    });
    matches.truncate(max_results);
    matches
}

struct IndexedSymbolRow<'a> {
    path: &'a str,
    module: String,
    sym: &'a IndexedSymbol,
    stems: Vec<String>,
    non_stop: usize,
}

type ClashKey<'a> = (&'a str, usize, &'a str, &'a str, usize, &'a str);

impl SymbolClash {
    fn from_key(key: ClashKey<'_>, score: f64, shared_stems: Vec<String>) -> Self {
        let (left_path, left_line, left_name, right_path, right_line, right_name) = key;
        Self {
            left_path: left_path.to_owned(),
            left_line,
            left_name: left_name.to_owned(),
            right_path: right_path.to_owned(),
            right_line,
            right_name: right_name.to_owned(),
            score,
            shared_stems,
        }
    }
}

/// Finds cross-module symbol clashes across the entire indexed workspace.
#[must_use]
pub fn find_all_clashes(
    index: &WorkspaceIndex,
    config: &CollisionConfig,
    limit: usize,
) -> Vec<SymbolClash> {
    let items = collect_clash_rows(index, config);
    let pairs = collect_candidate_pairs(&items, config);

    let mut by_key: BTreeMap<ClashKey<'_>, SymbolClash> = BTreeMap::new();
    for (a_idx, b_idx) in pairs {
        let (Some(a), Some(b)) = (items.get(a_idx), items.get(b_idx)) else {
            continue;
        };
        if a.path == b.path || (a.module == b.module && a.sym.container == b.sym.container) {
            continue;
        }
        if a.non_stop == 0 || b.non_stop == 0 {
            continue;
        }
        if let Some((score, shared)) = score_symbol_pair(
            &a.sym.name,
            &a.stems,
            Some(a.sym.param_arity),
            b.sym,
            config,
        ) {
            let (left, right) = if (a.path, a.sym.line, a.sym.name.as_str())
                <= (b.path, b.sym.line, b.sym.name.as_str())
            {
                (a, b)
            } else {
                (b, a)
            };
            let key: ClashKey<'_> = (
                left.path,
                left.sym.line,
                left.sym.name.as_str(),
                right.path,
                right.sym.line,
                right.sym.name.as_str(),
            );
            let should_insert = by_key
                .get(&key)
                .is_none_or(|existing| score > existing.score);
            if should_insert {
                by_key.insert(key, SymbolClash::from_key(key, score, shared));
            }
        }
    }

    let mut clashes: Vec<SymbolClash> = by_key.into_values().collect();
    clashes.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.left_path.cmp(&b.left_path))
            .then_with(|| a.left_line.cmp(&b.left_line))
            .then_with(|| a.left_name.cmp(&b.left_name))
            .then_with(|| a.right_path.cmp(&b.right_path))
            .then_with(|| a.right_line.cmp(&b.right_line))
            .then_with(|| a.right_name.cmp(&b.right_name))
    });
    clashes.truncate(limit);
    clashes
}

fn collect_clash_rows<'a>(
    index: &'a WorkspaceIndex,
    config: &CollisionConfig,
) -> Vec<IndexedSymbolRow<'a>> {
    let mut items = Vec::new();
    for entry in index.entries() {
        if !config.include_tests && is_test_path(&entry.path) {
            continue;
        }
        let module = file_module_key(&entry.path);
        for sym in &entry.symbols {
            if !is_clash_eligible(sym, config) {
                continue;
            }
            let stems = normalized_stems(&sym.name, config);
            let non_stop = count_non_stop_stems(&stems, config);
            if (stems.len() >= config.min_stems && non_stop > 0)
                || is_distinctive_single_stem(&stems, non_stop)
            {
                items.push(IndexedSymbolRow {
                    path: entry.path.as_str(),
                    module: module.clone(),
                    sym,
                    stems,
                    non_stop,
                });
            }
        }
    }
    items
}

fn collect_candidate_pairs(
    items: &[IndexedSymbolRow<'_>],
    config: &CollisionConfig,
) -> Vec<(usize, usize)> {
    let mut stem_buckets: Vec<(&str, usize)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        for stem in &item.stems {
            if !is_stopword(stem, config) {
                stem_buckets.push((stem.as_str(), idx));
            }
        }
    }
    stem_buckets.sort_unstable();

    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    while start < stem_buckets.len() {
        let key = stem_buckets.get(start).map_or("", |(s, _)| *s);
        let mut end = start + 1;
        while end < stem_buckets.len() && stem_buckets.get(end).is_some_and(|(s, _)| *s == key) {
            end += 1;
        }
        let bucket = stem_buckets.get(start..end).unwrap_or(&[]);
        if bucket.len() >= 2 && bucket.len() <= 64 {
            for i in 0..bucket.len() {
                let Some(&(_, a)) = bucket.get(i) else {
                    continue;
                };
                for j in (i + 1)..bucket.len() {
                    let Some(&(_, b)) = bucket.get(j) else {
                        continue;
                    };
                    if a != b {
                        pairs.push(if a < b { (a, b) } else { (b, a) });
                    }
                }
            }
        }
        start = end;
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}
