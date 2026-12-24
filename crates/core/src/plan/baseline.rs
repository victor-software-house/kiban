//! Three-tier structural baseline matching with five-signal Dice and longest
//! common subsequence (LCS) tiebreaks.

#[cfg(test)]
mod tests;

use std::cmp::Ordering;
use std::mem;

use blake3::Hasher;
use serde::{Deserialize, Serialize};

use crate::diagnostic::{Diagnostic, Span};

/// Default floor for the weighted Dice and LCS score.
pub const DEFAULT_DICE_LCS_FLOOR: f64 = 0.15;
/// Default weight for the finding line in Dice and LCS tiebreaks.
pub const DEFAULT_LINE_WEIGHT: f64 = 0.8;
/// Default weight for surrounding context lines in Dice and LCS tiebreaks.
pub const DEFAULT_CONTEXT_WEIGHT: f64 = 0.2;

/// Tunable parameters for the five-signal baseline tiebreak cascade.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TiebreakConfig {
    /// Minimum Dice and LCS score required to accept a tied Tier 2 or Tier 3
    /// match (default `0.15`).
    pub dice_lcs_floor: f64,
    /// Weight applied to the problem line score (default `0.8`).
    pub line_weight: f64,
    /// Weight applied to surrounding context lines (default `0.2`).
    pub context_weight: f64,
}

impl Default for TiebreakConfig {
    fn default() -> Self {
        Self {
            dice_lcs_floor: DEFAULT_DICE_LCS_FLOOR,
            line_weight: DEFAULT_LINE_WEIGHT,
            context_weight: DEFAULT_CONTEXT_WEIGHT,
        }
    }
}

/// Depth-2 structural trait bitmask for Tier-3 baseline hashes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShapeTraits(u8);

impl ShapeTraits {
    /// Bit 0: code block.
    pub const CODE_BLOCK: u8 = 1 << 0;
    /// Bit 1: collection literal.
    pub const COLLECTION_LITERAL: u8 = 1 << 1;
    /// Bit 2: case or match arm.
    pub const CASE_BRANCH: u8 = 1 << 2;
    /// Bit 3: type or class declaration.
    pub const TYPE_DECL: u8 = 1 << 3;
    /// Bit 4: function or method declaration.
    pub const FUNC_DECL: u8 = 1 << 4;

    /// Builds a trait set from a raw 5-bit mask.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0x1f)
    }

    /// Packs the five structural traits into a five-bit tag.
    #[must_use]
    pub const fn to_bits(self) -> u8 {
        self.0
    }

    /// Computes a deterministic depth-2 AST-shape hash from root and child
    /// trait bitmasks.
    #[must_use]
    pub fn depth2_hash(root: Self, child_masks: &[Self]) -> u64 {
        let mut h = Hasher::new();
        h.update(b"shape-d2:");
        h.update(&[root.to_bits()]);
        for child in child_masks {
            h.update(&[child.to_bits()]);
        }
        let digest = h.finalize();
        let bytes = digest.as_bytes();
        let mut out = [0u8; 8];
        if let Some(head) = bytes.get(..8) {
            out.copy_from_slice(head);
        }
        u64::from_le_bytes(out)
    }
}

/// Which baseline tier matched a live finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaselineMatchTier {
    /// Tier 1: rule, path, exact span, and snippet hash matched.
    Exact,
    /// Tier 2: rule, path, and snippet hash matched across a line shift.
    ShiftTolerant,
    /// Tier 3: rule, path, scope, and depth-2 AST shape matched.
    Structural,
    /// Tier 3 extract: rule, scope, and depth-2 AST shape matched across files.
    Extract,
}

/// Three-tier fingerprint row recorded for one baseline finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineRow {
    /// Rule identifier.
    pub rule_id: String,
    /// Repository-relative POSIX path.
    pub path: String,
    /// Source span of the baselined finding.
    pub span: Span,
    /// Optional enclosing function or type name.
    pub scope: Option<String>,
    /// Normalized finding line text.
    pub problem_line: String,
    /// Surrounding context lines around the finding.
    pub context: String,
    /// Tier 1 exact hash.
    pub exact_hash: [u8; 32],
    /// Tier 2 shift-tolerant hash.
    pub shift_hash: [u8; 32],
    /// Tier 3 structural hash (with file path).
    pub structural_hash: [u8; 32],
    /// Tier 3 extract hash (without file path).
    pub extract_hash: [u8; 32],
    /// Hash of normalized finding snippet.
    pub snippet_hash: [u8; 32],
}

impl BaselineRow {
    /// Builds a three-tier [`BaselineRow`] from a [`Diagnostic`] and source
    /// text.
    #[must_use]
    pub fn from_diagnostic(
        diag: &Diagnostic,
        source: &str,
        scope: Option<String>,
        ast_shape: u64,
    ) -> Self {
        let (problem_line, context) = extract_line_and_context(source, diag.span.line);
        let snippet = extract_snippet(source, diag.span, &problem_line);
        let norm_snippet = normalize_ws(&snippet);
        let snippet_hash = *blake3::hash(norm_snippet.as_bytes()).as_bytes();
        let scope_text = scope.as_deref().unwrap_or("");

        let exact_hash = hash_parts(&[
            b"t1",
            diag.rule_id.as_bytes(),
            diag.path.as_bytes(),
            format!(
                "{}:{}-{}:{}",
                diag.span.line, diag.span.column, diag.span.end_line, diag.span.end_column
            )
            .as_bytes(),
            &snippet_hash,
        ]);
        let shift_hash = hash_parts(&[
            b"t2",
            diag.rule_id.as_bytes(),
            diag.path.as_bytes(),
            &snippet_hash,
        ]);
        let shape_bytes = ast_shape.to_le_bytes();
        let structural_hash = hash_parts(&[
            b"t3",
            diag.rule_id.as_bytes(),
            diag.path.as_bytes(),
            scope_text.as_bytes(),
            &shape_bytes,
        ]);
        let extract_hash = hash_parts(&[
            b"t3x",
            diag.rule_id.as_bytes(),
            scope_text.as_bytes(),
            &shape_bytes,
        ]);

        Self {
            rule_id: diag.rule_id.clone(),
            path: diag.path.clone(),
            span: diag.span,
            scope,
            problem_line,
            context,
            exact_hash,
            shift_hash,
            structural_hash,
            extract_hash,
            snippet_hash,
        }
    }
}

/// Indexed set of [`BaselineRow`] entries supporting one-to-one matching.
#[derive(Debug, Default, Clone)]
pub struct StructuralBaseline {
    rows: Vec<BaselineRow>,
    by_exact: Vec<([u8; 32], usize)>,
    by_shift: Vec<([u8; 32], usize)>,
    by_structural: Vec<([u8; 32], usize)>,
    by_extract: Vec<([u8; 32], usize)>,
}

impl StructuralBaseline {
    /// Builds an indexed baseline from `rows`.
    #[must_use]
    pub fn from_rows(rows: Vec<BaselineRow>) -> Self {
        let mut by_exact = Vec::with_capacity(rows.len());
        let mut by_shift = Vec::with_capacity(rows.len());
        let mut by_structural = Vec::with_capacity(rows.len());
        let mut by_extract = Vec::with_capacity(rows.len());
        for (idx, row) in rows.iter().enumerate() {
            by_exact.push((row.exact_hash, idx));
            by_shift.push((row.shift_hash, idx));
            by_structural.push((row.structural_hash, idx));
            by_extract.push((row.extract_hash, idx));
        }
        by_exact.sort_unstable();
        by_shift.sort_unstable();
        by_structural.sort_unstable();
        by_extract.sort_unstable();
        Self {
            rows,
            by_exact,
            by_shift,
            by_structural,
            by_extract,
        }
    }

    /// Returns the number of rows in this baseline.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.rows.len()
    }

    /// Returns `true` when the baseline has zero rows.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Matches `live` rows one-to-one against this baseline using the 3-tier
    /// cascade and five-signal Dice and LCS tiebreaker.
    ///
    /// Returns a vector parallel to `live` with `Some((row_idx, tier))` for
    /// matched entries and `None` for new findings.
    #[must_use]
    pub fn match_rows(
        &self,
        live: &[BaselineRow],
        config: TiebreakConfig,
    ) -> Vec<Option<(usize, BaselineMatchTier)>> {
        let mut matched: Vec<Option<(usize, BaselineMatchTier)>> = vec![None; live.len()];
        let mut used_base: Vec<bool> = vec![false; self.rows.len()];

        // Pass 1: Tier 1 exact matches.
        for (live_idx, row) in live.iter().enumerate() {
            let cands = lookup_hash_bucket(&self.by_exact, row.exact_hash);
            if let Some(&(_, base_idx)) = cands
                .iter()
                .find(|&&(_, idx)| !used_base.get(idx).copied().unwrap_or(true))
            {
                if let Some(flag) = used_base.get_mut(base_idx) {
                    *flag = true;
                }
                if let Some(slot) = matched.get_mut(live_idx) {
                    *slot = Some((base_idx, BaselineMatchTier::Exact));
                }
            }
        }

        // Pass 2: Tier 2 shift-tolerant matches with five-signal tiebreak.
        self.match_tier(
            live,
            &mut matched,
            &mut used_base,
            &self.by_shift,
            |row| row.shift_hash,
            BaselineMatchTier::ShiftTolerant,
            config,
        );

        // Pass 3: Tier 3 structural matches within the same file.
        self.match_tier(
            live,
            &mut matched,
            &mut used_base,
            &self.by_structural,
            |row| row.structural_hash,
            BaselineMatchTier::Structural,
            config,
        );

        // Pass 4: Tier 3 extract sub-tier across moved files.
        self.match_tier(
            live,
            &mut matched,
            &mut used_base,
            &self.by_extract,
            |row| row.extract_hash,
            BaselineMatchTier::Extract,
            config,
        );

        matched
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal tier matcher passes explicit table, key extractor, and tiebreak settings"
    )]
    fn match_tier<F>(
        &self,
        live: &[BaselineRow],
        matched: &mut [Option<(usize, BaselineMatchTier)>],
        used_base: &mut [bool],
        table: &[([u8; 32], usize)],
        key_fn: F,
        tier: BaselineMatchTier,
        config: TiebreakConfig,
    ) where
        F: Fn(&BaselineRow) -> [u8; 32],
    {
        for (live_idx, row) in live.iter().enumerate() {
            if matched.get(live_idx).is_some_and(Option::is_some) {
                continue;
            }
            let cands = lookup_hash_bucket(table, key_fn(row));
            if cands.is_empty() {
                continue;
            }
            let available: Vec<usize> = cands
                .iter()
                .map(|&(_, idx)| idx)
                .filter(|&idx| !used_base.get(idx).copied().unwrap_or(true))
                .collect();
            if available.is_empty() {
                continue;
            }
            if let Some(best_idx) = self.pick_best_candidate(row, &available, config) {
                if let Some(flag) = used_base.get_mut(best_idx) {
                    *flag = true;
                }
                if let Some(slot) = matched.get_mut(live_idx) {
                    *slot = Some((best_idx, tier));
                }
            }
        }
    }

    fn pick_best_candidate(
        &self,
        live: &BaselineRow,
        candidates: &[usize],
        config: TiebreakConfig,
    ) -> Option<usize> {
        let mut best: Option<(usize, TiebreakKey)> = None;
        for &idx in candidates {
            let Some(base) = self.rows.get(idx) else {
                continue;
            };
            let score = weighted_dice_lcs(live, base, config);
            if score < config.dice_lcs_floor && candidates.len() > 1 {
                continue;
            }
            let key = TiebreakKey::from_pair(live, base, score);
            if best.is_none_or(|(_, prev)| key.is_better_than(&prev)) {
                best = Some((idx, key));
            }
        }
        best.map(|(idx, _)| idx)
    }
}

fn lookup_hash_bucket(table: &[([u8; 32], usize)], key: [u8; 32]) -> &[([u8; 32], usize)] {
    let start = table.partition_point(|&(k, _)| k < key);
    let end = table.partition_point(|&(k, _)| k <= key);
    table.get(start..end).unwrap_or(&[])
}

/// Five-signal tiebreak key ordered from strongest to weakest signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TiebreakKey {
    /// Signal 1: weighted Dice + LCS score quantized at `1e-9` step (higher
    /// wins).
    quantized_score: u64,
    /// Signal 2: exact snippet hash match (`1` beats `0`).
    snippet_match: u8,
    /// Signal 3: enclosing scope match (`1` beats `0`).
    scope_match: u8,
    /// Signal 4: column delta (lower wins).
    col_delta: usize,
    /// Signal 5: line delta (lower wins).
    line_delta: usize,
}

impl TiebreakKey {
    fn from_pair(live: &BaselineRow, base: &BaselineRow, score: f64) -> Self {
        let clamped = score.clamp(0.0, 1.0);
        let quantized_score = quantize_score(clamped);
        let snippet_match = u8::from(live.snippet_hash == base.snippet_hash);
        let scope_match = u8::from(live.scope.is_some() && live.scope == base.scope);
        let col_delta = live.span.column.abs_diff(base.span.column);
        let line_delta = live.span.line.abs_diff(base.span.line);
        Self {
            quantized_score,
            snippet_match,
            scope_match,
            col_delta,
            line_delta,
        }
    }

    const fn is_better_than(&self, other: &Self) -> bool {
        if self.quantized_score != other.quantized_score {
            return self.quantized_score > other.quantized_score;
        }
        if self.snippet_match != other.snippet_match {
            return self.snippet_match > other.snippet_match;
        }
        if self.scope_match != other.scope_match {
            return self.scope_match > other.scope_match;
        }
        if self.col_delta != other.col_delta {
            return self.col_delta < other.col_delta;
        }
        self.line_delta < other.line_delta
    }
}

fn quantize_score(score: f64) -> u64 {
    let scaled = (score * 1_000_000_000.0).round();
    format!("{scaled:.0}").parse::<u64>().unwrap_or(0)
}

/// Computes weighted Dice + LCS similarity on CamelCase and delimiter tokens.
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
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }

    let dice = multiset_dice(&a, &b);
    let lcs = lcs_ratio(&a, &b);
    f64::midpoint(dice, lcs)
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

fn extract_line_and_context(source: &str, one_based_line: usize) -> (String, String) {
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

fn extract_snippet(source: &str, span: Span, fallback: &str) -> String {
    if span.byte_end > span.byte_start
        && span.byte_end <= source.len()
        && let Some(slice) = source.get(span.byte_start..span.byte_end)
    {
        return slice.to_owned();
    }
    fallback.to_owned()
}

fn normalize_ws(text: &str) -> String {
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

fn hash_parts(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Hasher::new();
    for part in parts {
        h.update(part);
        h.update(&[0x1f]);
    }
    *h.finalize().as_bytes()
}
