//! Cross-case stem, signature, and bigram checks for symbol clashes.

#[cfg(test)]
mod tests;

use std::cmp::Ordering;

use kiban_index::{IndexConfig, IndexedSymbol, SymbolRole, WorkspaceIndex};
use serde::Serialize;

use crate::config::CollisionConfig;
use crate::graph::{ReferenceGraph, file_module_key, is_test_path};

/// One existing symbol matching a preflight clash query.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SymbolClashCandidate {
    /// Repository-relative path where the symbol is defined.
    pub path: String,
    /// 1-based line number of the declaration.
    pub line: usize,
    /// Declared symbol name.
    pub name: String,
    /// Normalized single-line signature.
    pub signature: String,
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
    if is_allowed_symbol(query_name, config) {
        return Vec::new();
    }
    let query_stems = normalized_stems(query_name, config);
    let query_non_stop = count_non_stop_stems(&query_stems, config);
    if query_stems.is_empty() || (query_non_stop == 0 && query_signature.is_none()) {
        return Vec::new();
    }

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
                    line: sym.line,
                    name: sym.name.clone(),
                    signature: sym.signature.clone(),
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
            .then_with(|| a.line.cmp(&b.line))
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

/// Finds cross-module symbol clashes across the entire indexed workspace.
#[must_use]
pub fn find_all_clashes(
    index: &WorkspaceIndex,
    config: &CollisionConfig,
    limit: usize,
) -> Vec<SymbolClash> {
    let items = collect_clash_rows(index, config);
    let pairs = collect_candidate_pairs(&items, config);

    let mut clashes = Vec::new();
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
            clashes.push(SymbolClash {
                left_path: a.path.to_owned(),
                left_line: a.sym.line,
                left_name: a.sym.name.clone(),
                right_path: b.path.to_owned(),
                right_line: b.sym.line,
                right_name: b.sym.name.clone(),
                score,
                shared_stems: shared,
            });
        }
    }

    clashes.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.left_path.cmp(&b.left_path))
            .then_with(|| a.right_path.cmp(&b.right_path))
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
            if stems.len() >= config.min_stems && non_stop > 0 {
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

fn score_symbol_pair(
    query_name: &str,
    query_stems: &[String],
    query_arity: Option<u16>,
    sym: &IndexedSymbol,
    config: &CollisionConfig,
) -> Option<(f64, Vec<String>)> {
    let target_stems = normalized_stems(&sym.name, config);
    if target_stems.is_empty() {
        return None;
    }

    let mut shared = Vec::new();
    for stem in query_stems {
        if target_stems.contains(stem) && !shared.contains(stem) {
            shared.push(stem.clone());
        }
    }
    if shared.is_empty() {
        return None;
    }

    let shared_non_stop = count_non_stop_stems(&shared, config);
    let exact_norm_match = query_stems == target_stems;
    let strong_arity = query_arity.is_some_and(|qa| qa > 0 && qa == sym.param_arity);

    // Stopword guard: require >= min_stems stems (with at least 1 non-stopword)
    // OR exact normalized stem match on a non-stopword name with matching
    // arity.
    let passes_guard = (shared.len() >= config.min_stems && shared_non_stop >= 1)
        || (exact_norm_match && shared_non_stop >= 1 && (shared.len() >= 2 || strong_arity));
    if !passes_guard {
        return None;
    }

    let union_len = {
        let mut union = query_stems.to_vec();
        for stem in &target_stems {
            if !union.contains(stem) {
                union.push(stem.clone());
            }
        }
        union.len().max(1)
    };
    let stem_jaccard = usize_to_f64(shared.len()) / usize_to_f64(union_len);

    // Ukkonen character bigram Jaccard on joined normalized stems.
    let q_flat = query_stems.join("");
    let t_flat = target_stems.join("");
    let bigram_sim = bigram_jaccard(&q_flat, &t_flat);

    let arity_sim = match query_arity {
        Some(qa) if qa == sym.param_arity => 1.0,
        Some(qa) => {
            let diff = qa.abs_diff(sym.param_arity);
            let denom = qa.max(sym.param_arity).max(1);
            (1.0 - f64::from(diff) / f64::from(denom)).max(0.0)
        }
        None => stem_jaccard,
    };

    let raw_blend = 0.15f64.mul_add(arity_sim, 0.30f64.mul_add(bigram_sim, 0.55 * stem_jaccard));
    let blended = if query_name.eq_ignore_ascii_case(&sym.name) || exact_norm_match {
        raw_blend.max(0.95)
    } else {
        raw_blend
    };

    (blended >= config.min_score).then_some((blended, shared))
}

fn bigram_jaccard(a: &str, b: &str) -> f64 {
    let mut a_bi = extract_bigrams(a);
    let mut b_bi = extract_bigrams(b);
    if a_bi.is_empty() && b_bi.is_empty() {
        return 1.0;
    }
    if a_bi.is_empty() || b_bi.is_empty() {
        return 0.0;
    }
    a_bi.sort_unstable();
    a_bi.dedup();
    b_bi.sort_unstable();
    b_bi.dedup();

    let mut inter = 0usize;
    let mut i = 0usize;
    let mut j = 0usize;
    while let (Some(&av), Some(&bv)) = (a_bi.get(i), b_bi.get(j)) {
        match av.cmp(&bv) {
            Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
        }
    }
    let union = a_bi.len() + b_bi.len() - inter;
    if union == 0 { 0.0 } else { usize_to_f64(inter) / usize_to_f64(union) }
}

fn extract_bigrams(text: &str) -> Vec<u16> {
    let bytes: Vec<u8> = text
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    let mut out = Vec::with_capacity(bytes.len());
    for pair in bytes.windows(2) {
        if let [x, y] = pair {
            out.push((u16::from(*x) << 8) | u16::from(*y));
        }
    }
    out
}

fn is_clash_eligible(sym: &IndexedSymbol, config: &CollisionConfig) -> bool {
    matches!(sym.role, SymbolRole::Function | SymbolRole::TypeDecl)
        && !is_allowed_symbol(&sym.name, config)
}

fn is_allowed_symbol(name: &str, config: &CollisionConfig) -> bool {
    config.allow.iter().any(|allowed| allowed == name)
}

fn is_stopword(stem: &str, config: &CollisionConfig) -> bool {
    config
        .stopwords
        .iter()
        .any(|word| word.eq_ignore_ascii_case(stem))
}

fn count_non_stop_stems(stems: &[String], config: &CollisionConfig) -> usize {
    stems.iter().filter(|s| !is_stopword(s, config)).count()
}

fn estimate_arity(sig: &str) -> u16 {
    let Some(open) = sig.find('(') else {
        return 0;
    };
    let mut depth = 0usize;
    let mut commas = 0u16;
    let mut has_token = false;
    for byte in sig.as_bytes().get(open..).unwrap_or(&[]) {
        match *byte {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            b',' if depth == 1 => commas = commas.saturating_add(1),
            b' ' | b'\t' | b'\n' | b'\r' => {}
            _ if depth >= 1 => has_token = true,
            _ => {}
        }
    }
    if has_token { commas.saturating_add(1) } else { 0 }
}

fn usize_to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}
