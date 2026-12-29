//! Line-based gitignore and comment metadata parser for nested ignore files.

use std::collections::BTreeMap;

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{AuditLevel, Severity},
};

/// Rule ID when an ignore entry or nested rule matches zero files.
pub const UNUSED_IGNORE_RULE: &str = "kiban/unused-ignore";

/// Rule ID when an ignore entry or nested rule has no `reason`.
pub const MISSING_IGNORE_REASON_RULE: &str = "kiban/missing-ignore-reason";

/// Rule ID when a metadata tag in a nested ignore comment is malformed or
/// unknown.
pub const INVALID_IGNORE_TAG_RULE: &str = "kiban/invalid-ignore-tag";

/// Comment metadata tags attached to a nested ignore rule block.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NestedRuleMeta {
    /// Attached `# reason:` text from the contiguous comment block above.
    pub reason: Option<String>,
    /// Attached `# task:` identifier from the contiguous comment block above.
    pub task: Option<String>,
    /// Attached `# on-unused:` audit override from the comment block above.
    pub on_unused: Option<AuditLevel>,
    /// Any additional configured metadata tags attached to this rule block.
    pub extra: BTreeMap<String, String>,
}

impl NestedRuleMeta {
    fn clear(&mut self) {
        self.reason = None;
        self.task = None;
        self.on_unused = None;
        self.extra.clear();
    }
}

/// One parsed gitignore rule line from a nested ignore file with attached
/// comment metadata and exact source span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NestedIgnoreRule {
    /// Raw trimmed pattern text as written in the ignore file.
    pub raw_pattern: String,
    /// Normalized glob body without leading `!`, leading `/`, or trailing `/`.
    pub pattern: String,
    /// True when the rule starts with an unescaped `!` negation.
    pub negated: bool,
    /// True when the rule ends with `/` (matches directories only).
    pub dir_only: bool,
    /// True when the rule is anchored to its ignore file's folder.
    pub anchored: bool,
    /// Exact 1-indexed line and byte span in the nested ignore file.
    pub span: Span,
    /// Metadata tags attached from the contiguous comment block above.
    pub meta: NestedRuleMeta,
}

/// Result of parsing one nested ignore file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedNestedIgnoreFile {
    /// Repository-relative POSIX path to this nested ignore file.
    pub file_path: String,
    /// Parsed gitignore rules in file order.
    pub rules: Vec<NestedIgnoreRule>,
    /// Malformed or unrecognized comment tag diagnostics with exact line spans.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockState {
    CollectingTags,
    InRuleBlock,
}

/// Parses one nested ignore file into ordered [`NestedIgnoreRule`] items and
/// any tag diagnostics.
///
/// Contiguous `# <key>: <value>` lines attach to the following rule block and
/// reset on blank lines or when a new comment block starts after rules.
#[must_use]
pub fn parse_nested_ignore_file(
    file_path: &str,
    content: &str,
    allowed_keys: &[String],
) -> ParsedNestedIgnoreFile {
    let mut rules = Vec::new();
    let mut diagnostics = Vec::new();
    let mut pending = NestedRuleMeta::default();
    let mut state = BlockState::CollectingTags;
    let mut byte_offset = 0usize;

    for (idx, raw_segment) in content.split('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw_segment.strip_suffix('\r').unwrap_or(raw_segment);
        let byte_start = byte_offset;
        let byte_end = byte_start + line.len();
        byte_offset += raw_segment.len() + 1;

        let span = Span {
            line: line_no,
            column: 1,
            end_line: line_no,
            end_column: line.len() + 1,
            byte_start,
            byte_end,
        };

        if line.trim().is_empty() {
            pending.clear();
            state = BlockState::CollectingTags;
            continue;
        }

        if let Some(comment_rest) = line.strip_prefix('#') {
            if state == BlockState::InRuleBlock {
                pending.clear();
                state = BlockState::CollectingTags;
            }
            parse_comment_tag(
                file_path,
                span,
                comment_rest.trim(),
                allowed_keys,
                &mut pending,
                &mut diagnostics,
            );
            continue;
        }

        state = BlockState::InRuleBlock;
        if let Some(rule) = parse_rule_line(line, span, &pending) {
            rules.push(rule);
        }
    }

    ParsedNestedIgnoreFile {
        file_path: file_path.to_owned(),
        rules,
        diagnostics,
    }
}

fn parse_comment_tag(
    file_path: &str,
    span: Span,
    comment_body: &str,
    allowed_keys: &[String],
    pending: &mut NestedRuleMeta,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some((key_trimmed, raw_value)) = comment_body
        .split_once(':')
        .map(|(k, v)| (k.trim(), v))
        .filter(|(k, _)| !k.is_empty() && !k.contains(char::is_whitespace))
    else {
        return;
    };

    let normalized = key_trimmed.to_ascii_lowercase();
    let is_allowed = allowed_keys
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&normalized));

    match (is_allowed, raw_value.trim()) {
        (false, _) if is_lowercase_tag_token(key_trimmed) => {
            diagnostics.push(tag_diagnostic(
                file_path,
                span,
                Severity::Warn,
                format!(
                    "unknown nested ignore tag `{key_trimmed}` (allowed: {})",
                    allowed_keys.join(", ")
                ),
                "Use a configured metadata tag key or add it to `ignore.nested_metadata_keys`.",
            ));
        }
        (false, _) => {}
        (true, "") => {
            diagnostics.push(tag_diagnostic(
                file_path,
                span,
                Severity::Error,
                format!("empty value for nested ignore tag `{normalized}`"),
                "Provide a non-empty value after the colon.",
            ));
        }
        (true, value) => record_tag(file_path, span, &normalized, value, pending, diagnostics),
    }
}

fn record_tag(
    file_path: &str,
    span: Span,
    normalized: &str,
    value: &str,
    pending: &mut NestedRuleMeta,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match normalized {
        "reason" => pending.reason = Some(value.to_owned()),
        "task" => pending.task = Some(value.to_owned()),
        "on-unused" => match AuditLevel::parse(value) {
            Ok(level) => pending.on_unused = Some(level),
            Err(_) => diagnostics.push(tag_diagnostic(
                file_path,
                span,
                Severity::Error,
                format!(
                    r#"invalid `# on-unused:` value `{value}`: expected "ignore", "warn", or "error""#
                ),
                "Set `# on-unused:` to `ignore`, `warn`, or `error`.",
            )),
        },
        _ => {
            pending.extra.insert(normalized.to_owned(), value.to_owned());
        }
    }
}

fn is_lowercase_tag_token(raw: &str) -> bool {
    raw.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn parse_rule_line(line: &str, span: Span, pending: &NestedRuleMeta) -> Option<NestedIgnoreRule> {
    let trimmed = trim_trailing_unescaped_spaces(line);
    if trimmed.is_empty() {
        return None;
    }

    let (negated, after_prefix) = match (
        trimmed.strip_prefix(r"\#"),
        trimmed.strip_prefix(r"\!"),
        trimmed.strip_prefix('!'),
    ) {
        (Some(escaped), _, _) => (false, format!("#{escaped}")),
        (_, Some(escaped), _) => (false, format!("!{escaped}")),
        (_, _, Some(rest)) => (true, rest.to_owned()),
        (None, None, None) => (false, trimmed.clone()),
    };

    let (dir_only, after_dir) = after_prefix
        .strip_suffix('/')
        .map_or((false, after_prefix.as_str()), |rest| (true, rest));

    let (anchored, body) = after_dir
        .strip_prefix('/')
        .map_or_else(|| (after_dir.contains('/'), after_dir), |rest| (true, rest));

    (!body.is_empty()).then(|| NestedIgnoreRule {
        raw_pattern: trimmed,
        pattern: body.to_owned(),
        negated,
        dir_only,
        anchored,
        span,
        meta: pending.clone(),
    })
}

fn trim_trailing_unescaped_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut pending_spaces = 0usize;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&' ') {
            for _ in 0..pending_spaces {
                out.push(' ');
            }
            pending_spaces = 0;
            let _ = chars.next();
            out.push(' ');
        } else if ch == ' ' || ch == '\t' {
            pending_spaces += 1;
        } else {
            for _ in 0..pending_spaces {
                out.push(' ');
            }
            pending_spaces = 0;
            out.push(ch);
        }
    }
    out
}

fn tag_diagnostic(
    file_path: &str,
    span: Span,
    severity: Severity,
    message: String,
    note: &str,
) -> Diagnostic {
    Diagnostic {
        rule_id: INVALID_IGNORE_TAG_RULE.to_owned(),
        path: file_path.to_owned(),
        span,
        severity,
        message,
        note: Some(note.to_owned()),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}
