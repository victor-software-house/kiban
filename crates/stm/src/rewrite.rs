//! Rewrite rendering with safe parens and [`EditPlan`] output.

#[cfg(test)]
mod tests;

use std::{collections::BTreeMap, path::PathBuf};

use kiban_core::{
    error::KibanError,
    plan::{ByteEdit, EditPlan, FileEditPlan},
};
use kiban_syntax::{Parser, lang::Language};

use crate::{
    config::StmConfig,
    matcher::{CaptureSpan, MatchResult, eval_luau_transform},
    template::wrap_snippet_for_lang,
};

/// Parameters controlling rewrite plan generation for one file.
#[derive(Debug, Clone)]
pub struct RewriteRequest<'a> {
    /// Stable rule or rewrite plan ID.
    pub id: &'a str,
    /// Human-readable summary of the rewrite.
    pub summary: &'a str,
    /// Target language grammar.
    pub lang: Language,
    /// Repository-relative file path.
    pub file_path: PathBuf,
    /// Replacement template (using `$VAR` / `$$$ARGS` or configured sigils).
    pub replacement_template: &'a str,
    /// Optional pure Luau transform body overriding template rendering.
    pub transform_luau: Option<&'a str>,
}

/// Result of rendering one matched replacement with confidence score.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedRewrite {
    /// Final replacement text (with safe parens added if needed).
    pub text: String,
    /// Confidence in `[0.0, 1.0]` (`0.95` when clean, `0.50` on parse error).
    pub confidence: f32,
}

/// Renders `replacement_template` for one match.
///
/// Wraps single-slot captures in parens when re-parsing shifts precedence.
///
/// # Errors
///
/// Returns [`KibanError`] when an optional Luau `transform` hook fails.
pub fn render_rewrite(
    lang: Language,
    replacement_template: &str,
    captures: &BTreeMap<String, CaptureSpan>,
    config: &StmConfig,
    transform_luau: Option<&str>,
) -> Result<RenderedRewrite, KibanError> {
    let text = match transform_luau {
        Some(luau_body) => {
            eval_luau_transform(luau_body, captures, config.luau_predicate_timeout_ms)?
        }
        None => render_template_text(lang, replacement_template, captures, config),
    };
    let confidence = if parses_cleanly(lang, &text) { 0.95 } else { 0.50 };
    Ok(RenderedRewrite { text, confidence })
}

fn render_template_text(
    lang: Language,
    replacement_template: &str,
    captures: &BTreeMap<String, CaptureSpan>,
    config: &StmConfig,
) -> String {
    let (single_sigil, variadic_sigil) = config.sigils_for(lang);
    let (plain, placements) = substitute_with_spans(
        replacement_template,
        single_sigil,
        variadic_sigil,
        captures,
        &[],
    );

    if !config.auto_parenthesize {
        return plain;
    }

    let need_parens: Vec<usize> = placements
        .iter()
        .enumerate()
        .filter(|(_, placement)| {
            !placement.is_variadic
                && !capture_stays_intact(lang, &plain, placement.start, placement.end)
        })
        .map(|(slot_idx, _)| slot_idx)
        .collect();

    if need_parens.is_empty() {
        plain
    } else {
        substitute_with_spans(
            replacement_template,
            single_sigil,
            variadic_sigil,
            captures,
            &need_parens,
        )
        .0
    }
}

/// Builds an [`EditPlan`] for non-overlapping matches in one file.
///
/// # Errors
///
/// Fails with [`KibanError`] when rewrite or edit checks fail.
pub fn build_edit_plan_for_file(
    request: &RewriteRequest<'_>,
    original: &str,
    matches: &[MatchResult],
    config: &StmConfig,
) -> Result<EditPlan, KibanError> {
    let mut sorted_matches: Vec<&MatchResult> = matches.iter().collect();
    sorted_matches.sort_by(|a, b| {
        a.byte_start
            .cmp(&b.byte_start)
            .then_with(|| b.byte_end.cmp(&a.byte_end))
    });

    let mut edits = Vec::new();
    let mut cursor = 0usize;
    let mut min_conf = 1.0f32;

    for matched in sorted_matches {
        if matched.byte_start < cursor {
            continue;
        }
        let rendered = render_rewrite(
            request.lang,
            request.replacement_template,
            &matched.captures,
            config,
            request.transform_luau,
        )?;
        min_conf = min_conf.min(rendered.confidence);
        edits.push(ByteEdit {
            start: matched.byte_start,
            end: matched.byte_end,
            replacement: rendered.text,
        });
        cursor = matched.byte_end;
    }

    let files = if edits.is_empty() {
        Vec::new()
    } else {
        vec![FileEditPlan::new(
            request.file_path.clone(),
            original,
            edits,
        )?]
    };

    Ok(EditPlan {
        id: request.id.to_owned(),
        summary: request.summary.to_owned(),
        confidence: if files.is_empty() { 1.0 } else { min_conf },
        files,
        evidence: None,
    })
}

struct Placement {
    start: usize,
    end: usize,
    is_variadic: bool,
}

fn substitute_with_spans(
    template: &str,
    single_sigil: &str,
    variadic_sigil: &str,
    captures: &BTreeMap<String, CaptureSpan>,
    wrap_indices: &[usize],
) -> (String, Vec<Placement>) {
    let mut out = String::with_capacity(template.len() + 32);
    let mut placements = Vec::new();
    let bytes = template.as_bytes();
    let mut idx = 0usize;

    while idx < bytes.len() {
        let rest = template.get(idx..).unwrap_or("");
        if rest.starts_with(variadic_sigil) {
            let after = idx + variadic_sigil.len();
            let len = scan_upper_name(bytes, after);
            if len > 0 {
                let name = template.get(after..after + len).unwrap_or("");
                if let Some(span) = captures.get(name) {
                    let start = out.len();
                    out.push_str(&span.text);
                    placements.push(Placement {
                        start,
                        end: out.len(),
                        is_variadic: true,
                    });
                    idx = after + len;
                    continue;
                }
            }
        }
        if rest.starts_with(single_sigil) {
            let after = idx + single_sigil.len();
            let len = scan_upper_name(bytes, after);
            if len > 0 {
                let name = template.get(after..after + len).unwrap_or("");
                if let Some(span) = captures.get(name) {
                    let slot_idx = placements.len();
                    let start = out.len();
                    if wrap_indices.contains(&slot_idx) {
                        out.push('(');
                        out.push_str(&span.text);
                        out.push(')');
                    } else {
                        out.push_str(&span.text);
                    }
                    placements.push(Placement {
                        start,
                        end: out.len(),
                        is_variadic: false,
                    });
                    idx = after + len;
                    continue;
                }
            }
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            idx += ch.len_utf8();
        } else {
            break;
        }
    }

    (out, placements)
}

fn scan_upper_name(bytes: &[u8], start: usize) -> usize {
    let Some(&first) = bytes.get(start) else {
        return 0;
    };
    if !(first.is_ascii_uppercase() || first == b'_') {
        return 0;
    }
    let mut len = 1usize;
    while let Some(&b) = bytes.get(start + len) {
        if b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' {
            len += 1;
        } else {
            break;
        }
    }
    len
}

fn parser_for_lang(lang: Language) -> Option<Parser> {
    let grammar = lang.try_grammar()?;
    let mut parser = Parser::new();
    parser.set_language(&grammar).ok()?;
    Some(parser)
}

fn parses_cleanly(lang: Language, snippet: &str) -> bool {
    let Some(mut parser) = parser_for_lang(lang) else {
        return false;
    };
    wrap_snippet_for_lang(lang, snippet)
        .into_iter()
        .any(|(wrapped, _, _)| {
            parser
                .parse(&wrapped, None)
                .is_some_and(|tree| !tree.root_node().has_error())
        })
}

/// Checks if `[cap_start..cap_end]` in `rendered` still parses as one node.
fn capture_stays_intact(lang: Language, rendered: &str, cap_start: usize, cap_end: usize) -> bool {
    if cap_start >= cap_end {
        return true;
    }
    parser_for_lang(lang).is_none_or(|mut parser| {
        wrap_snippet_for_lang(lang, rendered)
            .into_iter()
            .find_map(|(wrapped, base_offset, _)| {
                let tree = parser
                    .parse(&wrapped, None)
                    .filter(|t| !t.root_node().has_error())?;
                let abs_start = base_offset + cap_start;
                let abs_end = base_offset + cap_end;
                let intact = tree
                    .root_node()
                    .named_descendant_for_byte_range(abs_start, abs_end)
                    .is_some_and(|node| {
                        node.start_byte() == abs_start && node.end_byte() == abs_end
                    });
                Some(intact)
            })
            .unwrap_or(false)
    })
}
