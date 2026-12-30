//! Parse mute tags in comments and match stacked target lines.

use std::collections::BTreeSet;

use kiban_core::diagnostic::Span;

use super::{CommentSyntax, LEGACY_TOKEN, Suppression, SuppressionScope};

pub(super) enum ParsedDirective {
    BareLegacy,
    BareStructured,
    LegacyIds(Vec<String>),
    NextLine(Suppression),
    BlockDisable(Suppression),
    BlockEnable { rule_ids: Vec<String> },
}

pub(super) fn is_comment_node_with_syntax(kind: &str, syntax: CommentSyntax<'_>) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "multiline_comment"
    ) || syntax.ignored_nodes.iter().any(|extra| extra == kind)
}

pub(super) fn parse_directive_text(
    comment_text: &str,
    prefix: &str,
    span: Span,
    syntax: CommentSyntax<'_>,
) -> Option<ParsedDirective> {
    let trimmed_comment = comment_text.trim();
    if trimmed_comment.starts_with("///") || trimmed_comment.starts_with("//!") {
        return None;
    }
    let body = strip_comment_delimiter(trimmed_comment, syntax.comment_prefixes).trim_start();
    body.strip_prefix(LEGACY_TOKEN).map_or_else(
        || parse_structured_directive(body, prefix, span),
        parse_legacy_directive,
    )
}

fn parse_structured_directive(body: &str, prefix: &str, span: Span) -> Option<ParsedDirective> {
    let next_line_tok = format!("{prefix}-next-line");
    let enable_tok = format!("{prefix}-enable");
    let enable_alt = prefix
        .strip_suffix("-disable")
        .map(|stem| format!("{stem}-enable"));

    [
        (Some(next_line_tok.as_str()), StructuredForm::NextLine),
        (Some(enable_tok.as_str()), StructuredForm::Enable),
        (enable_alt.as_deref(), StructuredForm::Enable),
        (Some(prefix), StructuredForm::BlockDisable),
    ]
    .into_iter()
    .find_map(|(keyword, form)| {
        let rest = strip_directive_keyword(body, keyword?)?;
        Some(parse_structured_body(rest, form, span))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StructuredForm {
    NextLine,
    BlockDisable,
    Enable,
}

fn strip_directive_keyword<'a>(body: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = body.strip_prefix(keyword)?;
    if rest
        .as_bytes()
        .first()
        .is_some_and(|b| !b.is_ascii_whitespace() && *b != b':')
    {
        return None;
    }
    Some(rest)
}

fn parse_structured_body(rest: &str, form: StructuredForm, span: Span) -> ParsedDirective {
    let first_line = rest.lines().next().unwrap_or("");
    let cleaned = first_line.trim_end_matches("*/").trim();
    let trimmed = cleaned.strip_prefix(':').unwrap_or(cleaned).trim();

    let (rules_part, reason) = match trimmed.split_once("--") {
        Some((left, right)) => {
            let reason_text = right.trim();
            let reason_opt = (!reason_text.is_empty()).then(|| reason_text.to_owned());
            (left.trim(), reason_opt)
        }
        None => (trimmed, None),
    };

    let mut rule_ids = Vec::new();
    let mut task = None;
    for raw_tok in rules_part.split([',', ' ', '\t']) {
        let tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }
        if let Some(task_val) = extract_task_token(tok) {
            task = Some(task_val.to_owned());
            continue;
        }
        if is_rule_id_token(tok) {
            rule_ids.push(tok.to_owned());
        }
    }

    if task.is_none()
        && let Some(reason_text) = reason.as_deref()
    {
        task = extract_task_from_reason(reason_text).map(ToOwned::to_owned);
    }

    if rule_ids.is_empty() {
        return ParsedDirective::BareStructured;
    }

    match form {
        StructuredForm::NextLine => ParsedDirective::NextLine(Suppression {
            span,
            scope: SuppressionScope::Line(span.end_line + 1),
            rule_ids,
            reason,
            task,
            structured: true,
            removal_edit: None,
        }),
        StructuredForm::BlockDisable => ParsedDirective::BlockDisable(Suppression {
            span,
            scope: SuppressionScope::block(span.line, span.end_line),
            rule_ids,
            reason,
            task,
            structured: true,
            removal_edit: None,
        }),
        StructuredForm::Enable => ParsedDirective::BlockEnable { rule_ids },
    }
}

fn parse_legacy_directive(after: &str) -> Option<ParsedDirective> {
    if after
        .as_bytes()
        .first()
        .is_some_and(|byte| *byte != b':' && !byte.is_ascii_whitespace())
    {
        return None;
    }
    let rest = after.trim_start();
    if rest.is_empty() {
        Some(ParsedDirective::BareLegacy)
    } else {
        let id_list = rest.strip_prefix(':')?;
        let first_line = id_list.lines().next().unwrap_or("");
        let cleaned = first_line.trim_end_matches("*/").trim();
        let ids: Vec<String> = cleaned
            .split([',', ' ', '\t'])
            .map(str::trim)
            .filter(|token| !token.is_empty() && is_rule_id_token(token))
            .map(ToOwned::to_owned)
            .collect();
        if ids.is_empty() {
            Some(ParsedDirective::BareLegacy)
        } else {
            Some(ParsedDirective::LegacyIds(ids))
        }
    }
}

fn strip_comment_delimiter<'a>(comment: &'a str, custom_prefixes: &[String]) -> &'a str {
    if let Some(stripped) = custom_prefixes
        .iter()
        .filter(|prefix| !prefix.is_empty())
        .find_map(|prefix| comment.strip_prefix(prefix.as_str()))
    {
        return stripped;
    }
    comment
        .strip_prefix("//")
        .or_else(|| {
            comment
                .strip_prefix("/*")
                .map(|rest| rest.strip_suffix("*/").unwrap_or(rest))
        })
        .or_else(|| comment.strip_prefix("--"))
        .or_else(|| comment.strip_prefix('#'))
        .unwrap_or(comment)
}

fn extract_task_token(raw: &str) -> Option<&str> {
    let body = raw
        .strip_prefix("task=")
        .or_else(|| raw.strip_prefix("task:"))?;
    let trimmed = body.trim_end_matches(['.', ',', ';', ')', ']']);
    (!trimmed.is_empty()).then_some(trimmed)
}

fn extract_task_from_reason(reason_text: &str) -> Option<&str> {
    reason_text
        .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, ',' | ';'))
        .find_map(|raw| {
            let no_punct = raw.trim_end_matches(['.', ',', ';']);
            let wrapped = (no_punct.starts_with('(') && no_punct.ends_with(')'))
                || (no_punct.starts_with('[') && no_punct.ends_with(']'));
            let value = extract_task_token(no_punct.trim_matches(['(', ')', '[', ']']))?;
            let looks_like_id = value
                .bytes()
                .any(|b| b.is_ascii_digit() || matches!(b, b'-' | b'_'));
            (wrapped || looks_like_id).then_some(value)
        })
}

fn is_rule_id_token(token: &str) -> bool {
    token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b':'))
}

pub(super) fn line_has_code_before(source: &[u8], byte_start: usize) -> bool {
    let prefix = source.get(..byte_start.min(source.len())).unwrap_or(source);
    let line_start = prefix
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |idx| idx + 1);
    prefix
        .get(line_start..)
        .unwrap_or(&[])
        .iter()
        .any(|b| !b.is_ascii_whitespace())
}

pub(super) fn finalize_stacked_targets(raw: Vec<Suppression>, out: &mut Vec<Suppression>) {
    let directive_lines: BTreeSet<usize> = raw.iter().map(|entry| entry.span.line).collect();
    for mut entry in raw {
        if let SuppressionScope::Line(mut target) = entry.scope
            && target > entry.span.line
        {
            while directive_lines.contains(&target) {
                target += 1;
            }
            entry.scope = SuppressionScope::Line(target);
        }
        out.push(entry);
    }
}
