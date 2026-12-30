//! Dice and longest common subsequence (LCS) match helpers.

use std::{cmp::Ordering, mem};

use blake3::Hasher;

use super::{BaselineRow, TiebreakConfig};
use crate::diagnostic::Span;

/// Computes weighted Dice and LCS score on split tokens.
#[must_use]
pub fn weighted_dice_lcs(live: &BaselineRow, base: &BaselineRow, config: TiebreakConfig) -> f64 {
    let line_sim = dice_lcs_similarity(&live.problem_line, &base.problem_line);
    let ctx_sim = dice_lcs_similarity(&live.context, &base.context);
    let total_w = config.line_weight + config.context_weight;
    if total_w <= 0.0 {
        return line_sim;
    }
    config
        .line_weight
        .mul_add(line_sim, config.context_weight * ctx_sim)
        / total_w
}

fn dice_lcs_similarity(left: &str, right: &str) -> f64 {
    let a = tokenize_camel_and_delims(left);
    let b = tokenize_camel_and_delims(right);
    match (a.is_empty(), b.is_empty()) {
        (true, true) => 1.0,
        (true, false) | (false, true) => 0.0,
        (false, false) => f64::midpoint(multiset_dice(&a, &b), lcs_ratio(&a, &b)),
    }
}

fn tokenize_camel_and_delims(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;

    for ch in text.chars() {
        if ch.is_ascii_whitespace() {
            flush_token(&mut cur, &mut tokens);
            prev_lower = false;
        } else if ch.is_ascii_alphanumeric() {
            if prev_lower && ch.is_ascii_uppercase() {
                flush_token(&mut cur, &mut tokens);
            }
            cur.push(ch.to_ascii_lowercase());
            prev_lower = ch.is_ascii_lowercase();
        } else {
            flush_token(&mut cur, &mut tokens);
            if ch != '_' {
                tokens.push(ch.to_string());
            }
            prev_lower = false;
        }
    }
    flush_token(&mut cur, &mut tokens);
    tokens
}

fn flush_token(cur: &mut String, tokens: &mut Vec<String>) {
    if !cur.is_empty() {
        tokens.push(mem::take(cur));
    }
}

fn multiset_dice(a: &[String], b: &[String]) -> f64 {
    let mut sa: Vec<&str> = a.iter().map(String::as_str).collect();
    let mut sb: Vec<&str> = b.iter().map(String::as_str).collect();
    sa.sort_unstable();
    sb.sort_unstable();
    let mut i = 0usize;
    let mut j = 0usize;
    let mut overlap = 0usize;
    while let (Some(&va), Some(&vb)) = (sa.get(i), sb.get(j)) {
        match va.cmp(vb) {
            Ordering::Equal => {
                overlap += 1;
                i += 1;
                j += 1;
            }
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
        }
    }
    ratio_f64(overlap.saturating_mul(2), a.len() + b.len())
}

fn lcs_ratio(a: &[String], b: &[String]) -> f64 {
    let cap_a = a.len().min(128);
    let cap_b = b.len().min(128);
    let sa = a.get(..cap_a).unwrap_or(a);
    let sb = b.get(..cap_b).unwrap_or(b);
    let mut prev = vec![0usize; sb.len() + 1];
    let mut cur = vec![0usize; sb.len() + 1];

    for tok_a in sa {
        for (j, tok_b) in sb.iter().enumerate() {
            let best = if tok_a == tok_b {
                prev.get(j).copied().unwrap_or(0) + 1
            } else {
                prev.get(j + 1)
                    .copied()
                    .unwrap_or(0)
                    .max(cur.get(j).copied().unwrap_or(0))
            };
            if let Some(slot) = cur.get_mut(j + 1) {
                *slot = best;
            }
        }
        mem::swap(&mut prev, &mut cur);
        cur.fill(0);
    }
    let lcs_len = prev.get(sb.len()).copied().unwrap_or(0);
    ratio_f64(lcs_len.saturating_mul(2), sa.len() + sb.len())
}

fn ratio_f64(num: usize, den: usize) -> f64 {
    if den == 0 {
        return 0.0;
    }
    let n = u32::try_from(num).unwrap_or(u32::MAX);
    let d = u32::try_from(den).unwrap_or(u32::MAX);
    f64::from(n) / f64::from(d)
}

pub(super) fn extract_line_and_context(source: &str, one_based_line: usize) -> (String, String) {
    let lines: Vec<&str> = source.lines().collect();
    if lines.is_empty() {
        return (String::new(), String::new());
    }
    let idx = one_based_line.saturating_sub(1).min(lines.len() - 1);
    let problem = lines.get(idx).copied().unwrap_or("").trim().to_owned();
    let start = idx.saturating_sub(2);
    let end = (idx + 3).min(lines.len());
    let mut ctx = String::new();
    for (cur_idx, line) in lines
        .get(start..end)
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(off, text)| (start + off, *text))
    {
        if cur_idx != idx {
            ctx.push_str(line.trim());
            ctx.push(' ');
        }
    }
    (problem, ctx)
}

pub(super) fn extract_snippet(source: &str, span: Span, fallback: &str) -> String {
    if span.byte_end > span.byte_start
        && span.byte_end <= source.len()
        && let Some(slice) = source.get(span.byte_start..span.byte_end)
    {
        return slice.to_owned();
    }
    fallback.to_owned()
}

pub(super) fn normalize_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_ws = true;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    while out.ends_with(' ') {
        let _ = out.pop();
    }
    out
}

pub(super) fn hash_parts(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Hasher::new();
    for part in parts {
        h.update(part);
        h.update(&[0x1f]);
    }
    *h.finalize().as_bytes()
}
