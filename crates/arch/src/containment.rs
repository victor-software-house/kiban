//! Plane B code containment rules across clone matchers and idle checks.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use globset::Glob;
use kiban_core::cache::DuplicateFragment;
use kiban_core::diagnostic::{Diagnostic, RelatedLocation};
use kiban_core::plan::Severity;
use kiban_duplicates::{DuplicateConfig, TestScope, detect_duplicates, extract_fragments};
use kiban_index::FileIndexEntry;
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;

use crate::config::{ContainmentConfig, ContainmentRule};
use crate::contracts::pattern_matches;
use crate::line_span;

/// Source snapshot for one target symbol or file being contained.
#[derive(Debug, Clone)]
struct ProtectedSlice {
    path: String,
    lang: Language,
    symbol_name: String,
    line: usize,
    source: String,
}

struct PreparedSlice<'a> {
    slice: &'a ProtectedSlice,
    virtual_path: String,
    fragments: Vec<DuplicateFragment>,
    raw_tokens: Vec<String>,
    norm_tokens: Vec<String>,
}

struct PreparedCandidate<'a> {
    entry: &'a FileIndexEntry,
    fragments: Vec<DuplicateFragment>,
    raw_tokens: Vec<String>,
    norm_tokens: Vec<String>,
}

fn prepare_fragments(
    parser: &mut Parser,
    path: &str,
    lang: Language,
    src: &str,
    dup_cfg: &DuplicateConfig,
) -> Vec<DuplicateFragment> {
    let Some(grammar) = lang.try_grammar() else {
        return Vec::new();
    };
    if parser.set_language(&grammar).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(src, None) else {
        return Vec::new();
    };
    extract_fragments(path, lang, &tree, src.as_bytes(), dup_cfg)
}

/// Runs all Plane B containment rules on indexed workspace files.
#[must_use]
pub fn evaluate_containment(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &ContainmentConfig,
) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for rule in &config.rules {
        if rule.severity == Severity::Off {
            continue;
        }
        evaluate_one_rule(repo_root, entries, rule, config.on_idle, &mut diags);
    }
    diags
}

fn evaluate_one_rule(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    rule: &ContainmentRule,
    default_on_idle: Severity,
    diags: &mut Vec<Diagnostic>,
) {
    let idle_severity = rule.on_idle.unwrap_or(default_on_idle);
    let slices = resolve_protected_slices(repo_root, entries, &rule.code);
    if slices.is_empty() {
        if idle_severity != Severity::Off {
            diags.push(Diagnostic {
                rule_id: "arch/containment-idle".to_owned(),
                severity: idle_severity,
                path: ".kiban/init.luau".to_owned(),
                span: line_span(1),
                message: format!(
                    "containment rule {:?} code target {:?} matched zero symbols",
                    rule.name, rule.code
                ),
                note: Some("update the code target or adjust on_idle".to_owned()),
                fix: None,
                related: Vec::new(),
            });
        }
        return;
    }

    let candidates: Vec<&FileIndexEntry> = entries
        .iter()
        .filter(|entry| {
            let in_not_in = rule
                .not_in
                .iter()
                .any(|pat| pattern_matches(pat, &entry.path));
            let in_allow = rule
                .allow
                .iter()
                .any(|pat| pattern_matches(pat, &entry.path));
            in_not_in && !in_allow
        })
        .collect();

    if candidates.is_empty() {
        if idle_severity != Severity::Off {
            diags.push(Diagnostic {
                rule_id: "arch/containment-idle".to_owned(),
                severity: idle_severity,
                path: ".kiban/init.luau".to_owned(),
                span: line_span(1),
                message: format!(
                    "containment rule {:?} not_in globs matched zero files",
                    rule.name
                ),
                note: Some("check not_in globs or adjust on_idle".to_owned()),
                fix: None,
                related: Vec::new(),
            });
        }
        return;
    }

    let dup_cfg = build_duplicate_config(rule);
    let (prepared_slices, prepared_cands) =
        prepare_containment_inputs(repo_root, &slices, &candidates, &dup_cfg);

    for prep_slice in &prepared_slices {
        let slice = prep_slice.slice;
        for cand in &prepared_cands {
            if cand.entry.path == slice.path || cand.entry.lang != slice.lang {
                continue;
            }
            if let Some(hit_line) = match_slice_against_candidate(prep_slice, cand, rule, &dup_cfg)
            {
                let note = rule.because.clone().unwrap_or_else(|| {
                    format!(
                        "protected target {}#{} must not be duplicated here",
                        slice.path, slice.symbol_name
                    )
                });
                diags.push(Diagnostic {
                    rule_id: "arch/containment".to_owned(),
                    severity: rule.severity,
                    path: cand.entry.path.clone(),
                    span: line_span(hit_line.max(1)),
                    message: format!(
                        "containment rule {:?}: copied protected code from {}#{}",
                        rule.name, slice.path, slice.symbol_name
                    ),
                    note: Some(note),
                    fix: None,
                    related: vec![RelatedLocation {
                        path: slice.path.clone(),
                        span: line_span(slice.line.max(1)),
                        message: format!("protected source {}", slice.symbol_name),
                    }],
                });
            }
        }
    }
}

fn prepare_containment_inputs<'a>(
    repo_root: &Path,
    slices: &'a [ProtectedSlice],
    candidates: &[&'a FileIndexEntry],
    dup_cfg: &DuplicateConfig,
) -> (Vec<PreparedSlice<'a>>, Vec<PreparedCandidate<'a>>) {
    let mut parser = Parser::new();
    let prepared_slices = slices
        .iter()
        .map(|slice| {
            let virtual_path = format!("__protected__/{}", slice.path);
            let fragments = prepare_fragments(
                &mut parser,
                &virtual_path,
                slice.lang,
                &slice.source,
                dup_cfg,
            );
            PreparedSlice {
                slice,
                virtual_path,
                fragments,
                raw_tokens: raw_tokens(&slice.source),
                norm_tokens: normalized_tokens(&slice.source),
            }
        })
        .collect();
    let prepared_cands = candidates
        .iter()
        .filter_map(|&cand| {
            let src = fs::read_to_string(repo_root.join(&cand.path)).ok()?;
            let fragments = prepare_fragments(&mut parser, &cand.path, cand.lang, &src, dup_cfg);
            Some(PreparedCandidate {
                entry: cand,
                fragments,
                raw_tokens: raw_tokens(&src),
                norm_tokens: normalized_tokens(&src),
            })
        })
        .collect();
    (prepared_slices, prepared_cands)
}

fn resolve_protected_slices(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    code_spec: &str,
) -> Vec<ProtectedSlice> {
    let (file_glob, sym_glob) = match code_spec.split_once('#') {
        Some((f, s)) => (f, Some(s)),
        None => (code_spec, None),
    };
    let sym_matcher = sym_glob.and_then(|pat| Glob::new(pat).ok().map(|g| g.compile_matcher()));
    let mut slices = Vec::new();

    for entry in entries {
        if !pattern_matches(file_glob, &entry.path) {
            continue;
        }
        let Ok(src) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        if let Some(matcher) = &sym_matcher {
            for sym in &entry.symbols {
                if matcher.is_match(&sym.name)
                    && let Some(text) = src.get(sym.byte_start..sym.byte_end)
                {
                    slices.push(ProtectedSlice {
                        path: entry.path.clone(),
                        lang: entry.lang,
                        symbol_name: sym.name.clone(),
                        line: sym.line,
                        source: text.to_owned(),
                    });
                }
            }
        } else {
            slices.push(ProtectedSlice {
                path: entry.path.clone(),
                lang: entry.lang,
                symbol_name: "*".to_owned(),
                line: 1,
                source: src,
            });
        }
    }
    slices
}

fn build_duplicate_config(rule: &ContainmentRule) -> DuplicateConfig {
    DuplicateConfig {
        warn_tokens: 12,
        error_tokens: 12,
        warn_lines: 3,
        error_lines: 3,
        test_scope: TestScope::IncludeTests,
        max_gap_stmts: if rule.tiers.contains(&2) { 2 } else { 0 },
        min_gap_similarity: rule.min_similarity,
        tier3_enabled: rule.tiers.contains(&3),
        tier3_min_sim: rule.min_similarity,
        ..DuplicateConfig::default()
    }
}

fn match_slice_against_candidate(
    slice: &PreparedSlice<'_>,
    cand: &PreparedCandidate<'_>,
    rule: &ContainmentRule,
    dup_cfg: &DuplicateConfig,
) -> Option<usize> {
    let cand_path = cand.entry.path.as_str();
    // Stage 1: Run kiban-duplicates across precomputed AST fragments.
    if !slice.fragments.is_empty() && !cand.fragments.is_empty() {
        let files = [
            (slice.virtual_path.as_str(), slice.fragments.as_slice()),
            (cand_path, cand.fragments.as_slice()),
        ];
        let diags = detect_duplicates(&files, dup_cfg, &BTreeMap::new());
        for diag in diags {
            if diag.path == cand_path {
                return Some(diag.span.line);
            }
            if let Some(rel) = diag.related.iter().find(|loc| loc.path == cand_path) {
                return Some(rel.span.line);
            }
        }
    }

    // Exact token check for Tier 1; multiset Jaccard for Tier 2 and 3.
    if slice.raw_tokens.len() < 12 || cand.raw_tokens.len() < 12 {
        return None;
    }

    if rule.tiers.contains(&1) && contains_subslice(&cand.raw_tokens, &slice.raw_tokens) {
        return Some(1);
    }

    if rule.tiers.contains(&2) || rule.tiers.contains(&3) {
        let sim = token_multiset_jaccard(&slice.norm_tokens, &cand.norm_tokens);
        if sim >= rule.min_similarity {
            return Some(1);
        }
    }
    None
}

fn raw_tokens(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in src.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            if !current.is_empty() {
                out.push(if current.chars().all(|c| c.is_ascii_digit()) {
                    "NUM".to_owned()
                } else {
                    current.clone()
                });
                current.clear();
            }
            if !ch.is_whitespace() {
                out.push(ch.to_string());
            }
        }
    }
    if !current.is_empty() {
        out.push(if current.chars().all(|c| c.is_ascii_digit()) {
            "NUM".to_owned()
        } else {
            current
        });
    }
    out
}

fn normalized_tokens(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in src.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            if !current.is_empty() {
                out.push(normalize_ident(&current));
                current.clear();
            }
            if !ch.is_whitespace() {
                out.push(ch.to_string());
            }
        }
    }
    if !current.is_empty() {
        out.push(normalize_ident(&current));
    }
    out
}

fn normalize_ident(tok: &str) -> String {
    if matches!(
        tok,
        "fn" | "pub"
            | "let"
            | "mut"
            | "if"
            | "else"
            | "return"
            | "for"
            | "while"
            | "match"
            | "struct"
            | "impl"
            | "function"
            | "const"
            | "var"
            | "func"
            | "local"
            | "end"
            | "true"
            | "false"
    ) {
        tok.to_owned()
    } else if tok.chars().all(|c| c.is_ascii_digit()) {
        "NUM".to_owned()
    } else {
        "ID".to_owned()
    }
}

fn contains_subslice(haystack: &[String], needle: &[String]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn token_multiset_jaccard(a: &[String], b: &[String]) -> f64 {
    let mut map_a: BTreeMap<&str, usize> = BTreeMap::new();
    let mut map_b: BTreeMap<&str, usize> = BTreeMap::new();
    for t in a {
        *map_a.entry(t.as_str()).or_insert(0) += 1;
    }
    for t in b {
        *map_b.entry(t.as_str()).or_insert(0) += 1;
    }
    let mut inter = 0usize;
    let mut union = 0usize;
    for (k, &ca) in &map_a {
        let cb = map_b.get(k).copied().unwrap_or(0);
        inter += ca.min(cb);
        union += ca.max(cb);
    }
    for (k, &cb) in &map_b {
        if !map_a.contains_key(k) {
            union += cb;
        }
    }
    if union == 0 {
        0.0
    } else {
        let i = f64::from(u32::try_from(inter).unwrap_or(u32::MAX));
        let u = f64::from(u32::try_from(union).unwrap_or(u32::MAX));
        i / u
    }
}
