//! Single-pass `kiban-ignore` comment parsing and suppression checks.

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::plan::Severity;
use tree_sitter::Tree;

use crate::node_span;

const DIRECTIVE_TOKEN: &str = "kiban-ignore";

/// Rule ID emitted when a `kiban-ignore` comment names no rule IDs.
pub const NO_BARE_IGNORE_RULE: &str = "kiban/no-bare-ignore";

/// Rule ID emitted when a `kiban-ignore: <id>` comment suppresses nothing.
pub const UNUSED_SUPPRESSION_RULE: &str = "kiban/unused-suppression";

/// Parsed `kiban-ignore` comment attached to one target line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppression {
    /// Span of the comment node containing the directive.
    pub span: Span,
    /// 1-indexed line number that this comment suppresses.
    pub target_line: usize,
    /// Rule IDs listed after `kiban-ignore:`.
    pub rule_ids: Vec<String>,
}

/// Collected suppressions and bare-ignore errors for one parsed file.
#[derive(Debug, Default)]
pub struct FileSuppressions {
    /// Valid suppression directives parsed from comments.
    pub entries: Vec<Suppression>,
    /// Diagnostics for bare `kiban-ignore` comments without rule IDs.
    pub errors: Vec<Diagnostic>,
}

/// Returns true when `comment_text` parses as a valid `kiban-ignore` directive.
#[must_use]
pub fn is_ignore_directive_comment(comment_text: &str) -> bool {
    parse_directive_text(comment_text).is_some()
}

/// Scans comment nodes in `tree` for `kiban-ignore` directives.
#[must_use]
pub fn collect_suppressions(path: &str, tree: &Tree, source: &[u8]) -> FileSuppressions {
    let mut out = FileSuppressions::default();
    let mut raw_entries = Vec::new();
    let mut cursor = tree.walk();

    loop {
        let node = cursor.node();
        if is_comment_node(node.kind())
            && let Ok(text) = node.utf8_text(source)
            && let Some(parsed) = parse_directive_text(text)
        {
            let span = node_span(node);
            match parsed {
                ParsedDirective::Bare => out.errors.push(Diagnostic {
                    rule_id: NO_BARE_IGNORE_RULE.to_owned(),
                    path: path.to_owned(),
                    span,
                    severity: Severity::Error,
                    message: "kiban-ignore must name at least one rule id".to_owned(),
                    note: Some("Write `kiban-ignore: <rule-id>` for each rule.".to_owned()),
                    fix: None,
                }),
                ParsedDirective::Ids(rule_ids) => {
                    let inline = line_has_code_before(source, node.start_byte());
                    let initial_target = if inline { span.line } else { span.end_line + 1 };
                    raw_entries.push((span, initial_target, rule_ids));
                }
            }
        }

        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                finalize_stacked_targets(&raw_entries, &mut out.entries);
                return out;
            }
        }
    }
}

/// Filters suppressed diagnostics and adds errors for unused suppressions.
#[must_use]
pub fn apply_suppressions(
    path: &str,
    suppressions: &FileSuppressions,
    diagnostics: Vec<Diagnostic>,
) -> Vec<Diagnostic> {
    let mut lookup: BTreeMap<(usize, &str), Vec<usize>> = BTreeMap::new();
    for (idx, entry) in suppressions.entries.iter().enumerate() {
        for rule_id in &entry.rule_ids {
            lookup
                .entry((entry.target_line, rule_id.as_str()))
                .or_default()
                .push(idx);
        }
    }

    let mut used: BTreeSet<(usize, &str)> = BTreeSet::new();
    let mut kept = Vec::with_capacity(diagnostics.len() + suppressions.errors.len());

    for diag in diagnostics {
        let key = (diag.span.line, diag.rule_id.as_str());
        if let Some(indices) = lookup.get(&key) {
            for &idx in indices {
                let Some(entry) = suppressions.entries.get(idx) else {
                    continue;
                };
                for rule_id in &entry.rule_ids {
                    if rule_id == &diag.rule_id {
                        used.insert((idx, rule_id.as_str()));
                    }
                }
            }
        } else {
            kept.push(diag);
        }
    }

    kept.extend(suppressions.errors.iter().cloned());

    for (idx, entry) in suppressions.entries.iter().enumerate() {
        for rule_id in &entry.rule_ids {
            if !used.contains(&(idx, rule_id.as_str())) {
                kept.push(Diagnostic {
                    rule_id: UNUSED_SUPPRESSION_RULE.to_owned(),
                    path: path.to_owned(),
                    span: entry.span,
                    severity: Severity::Error,
                    message: format!("unused kiban-ignore for rule {rule_id:?}"),
                    note: Some("Remove stale suppressions once the finding is gone.".to_owned()),
                    fix: None,
                });
            }
        }
    }

    kept
}

enum ParsedDirective {
    Bare,
    Ids(Vec<String>),
}

fn is_comment_node(syntax: &str) -> bool {
    matches!(
        syntax,
        "comment" | "line_comment" | "block_comment" | "multiline_comment"
    )
}

fn parse_directive_text(comment_text: &str) -> Option<ParsedDirective> {
    let trimmed_comment = comment_text.trim();
    if trimmed_comment.starts_with("///") || trimmed_comment.starts_with("//!") {
        return None;
    }
    let body = strip_comment_delimiter(trimmed_comment).trim_start();
    let after = body.strip_prefix(DIRECTIVE_TOKEN)?;
    if after
        .as_bytes()
        .first()
        .is_some_and(|byte| *byte != b':' && !byte.is_ascii_whitespace())
    {
        return None;
    }
    let rest = after.trim_start();
    if rest.is_empty() {
        return Some(ParsedDirective::Bare);
    }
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
        Some(ParsedDirective::Bare)
    } else {
        Some(ParsedDirective::Ids(ids))
    }
}

fn strip_comment_delimiter(comment: &str) -> &str {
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

fn is_rule_id_token(token: &str) -> bool {
    token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b':'))
}

fn line_has_code_before(source: &[u8], byte_start: usize) -> bool {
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

fn finalize_stacked_targets(raw: &[(Span, usize, Vec<String>)], out: &mut Vec<Suppression>) {
    let directive_lines: BTreeSet<usize> = raw.iter().map(|(span, _, _)| span.line).collect();
    for (span, initial_target, rule_ids) in raw {
        let mut target = *initial_target;
        if target > span.line {
            while directive_lines.contains(&target) {
                target += 1;
            }
        }
        out.push(Suppression {
            span: *span,
            target_line: target,
            rule_ids: rule_ids.clone(),
        });
    }
}
