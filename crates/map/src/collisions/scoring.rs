//! Scores symbol pairs with stopword and arity guards.

use std::cmp::Ordering;

use kiban_index::{IndexedSymbol, SymbolRole};

use super::normalized_stems;
use crate::config::CollisionConfig;

pub(super) fn is_distinctive_single_stem(stems: &[String], non_stop: usize) -> bool {
    stems.len() == 1 && non_stop == 1 && stems.first().is_some_and(|s| s.len() >= 5)
}

pub(super) fn score_symbol_pair(
    query_name: &str,
    query_stems: &[String],
    query_arity: Option<u16>,
    sym: &IndexedSymbol,
    config: &CollisionConfig,
) -> Option<(f64, Vec<String>)> {
    let target_stems = normalized_stems(&sym.name, config);
    let mut shared = Vec::new();
    for stem in query_stems {
        if target_stems.contains(stem) && !shared.contains(stem) {
            shared.push(stem.clone());
        }
    }

    let shared_non_stop = count_non_stop_stems(&shared, config);
    let exact_norm_match = query_stems == target_stems;
    let strong_arity = query_arity.is_some_and(|qa| qa > 0 && qa == sym.param_arity);

    // Stopword guard: require >= min_stems stems (with at least 1
    // non-stopword). Also allow an exact normalized non-stopword match with
    // matching arity or a distinctive single stem.
    let passes_guard = (shared.len() >= config.min_stems && shared_non_stop >= 1)
        || (exact_norm_match
            && shared_non_stop >= 1
            && (shared.len() >= 2
                || strong_arity
                || is_distinctive_single_stem(&shared, shared_non_stop)));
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
    match (a_bi.is_empty(), b_bi.is_empty()) {
        (true, true) => return 1.0,
        (true, false) | (false, true) => return 0.0,
        (false, false) => {}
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

pub(super) fn is_clash_eligible(sym: &IndexedSymbol, config: &CollisionConfig) -> bool {
    matches!(sym.role, SymbolRole::Function | SymbolRole::TypeDecl)
        && !is_allowed_symbol(&sym.name, config)
}

pub(super) fn is_allowed_symbol(name: &str, config: &CollisionConfig) -> bool {
    config.allow.iter().any(|allowed| allowed == name)
}

pub(super) fn is_stopword(stem: &str, config: &CollisionConfig) -> bool {
    config
        .stopwords
        .iter()
        .any(|word| word.eq_ignore_ascii_case(stem))
}

pub(super) fn count_non_stop_stems(stems: &[String], config: &CollisionConfig) -> usize {
    stems.iter().filter(|s| !is_stopword(s, config)).count()
}

pub(super) fn estimate_arity(sig: &str) -> u16 {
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
