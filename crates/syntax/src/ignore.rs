//! Inline mute comment parsing and range matching.
//!
//! Reads legacy `kiban-ignore: <rule>` tags and paired `<prefix>` /
//! `<prefix>-enable` ranges in `//`, `/* */`, `#`, and `--` comments.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use kiban_core::{
    diagnostic::{Diagnostic, Span, TextEdit},
    plan::{AuditLevel, DisableConfig, Severity},
};
use tree_sitter::Tree;

use crate::node_span;

const LEGACY_TOKEN: &str = "kiban-ignore";

const EMPTY_SPAN: Span = Span {
    line: 0,
    column: 0,
    end_line: 0,
    end_column: 0,
    byte_start: 0,
    byte_end: 0,
};

/// Rule ID when a mute tag names no rule.
pub const NO_BARE_IGNORE_RULE: &str = "kiban/no-bare-ignore";

/// Rule ID when a mute tag hides zero findings.
pub const UNUSED_SUPPRESSION_RULE: &str = "kiban/unused-suppression";

/// Rule ID when a mute tag lacks `-- <reason>`.
pub const MISSING_REASON_RULE: &str = "kiban/missing-suppression-reason";

/// Whether a mute covers one line or a paired range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressionScope {
    /// Mutes findings on `target_line`.
    Line(usize),
    /// Mutes findings in `[start_line, end_line]` inclusive.
    Block {
        /// First line in the muted range (1-based).
        start_line: usize,
        /// Last line in the muted range (1-based).
        end_line: usize,
    },
}

impl SuppressionScope {
    /// Builds a block suppression spanning `[start_line, end_line]` inclusive.
    #[must_use]
    pub const fn block(start_line: usize, end_line: usize) -> Self {
        Self::Block {
            start_line,
            end_line,
        }
    }
}

/// One parsed inline mute comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppression {
    /// Span of the comment that has the mute tag.
    pub span: Span,
    /// One line or a paired line range.
    pub scope: SuppressionScope,
    /// Exact rule IDs named by this tag.
    pub rule_ids: Vec<String>,
    /// Text after `--`, if present.
    pub reason: Option<String>,
    /// Task ID parsed from `task:<ID>` or `task=<ID>`, if present.
    pub task: Option<String>,
    /// True for `<prefix>*` tags and false for legacy `kiban-ignore`.
    pub structured: bool,
    /// Safe edit that deletes an unused native comment.
    pub removal_edit: Option<TextEdit>,
}

impl Suppression {
    /// Returns the primary 1-based target line (for single-line suppressions,
    /// `target_line`; for block ranges, `start_line`).
    #[must_use]
    pub const fn target_line(&self) -> usize {
        match self.scope {
            SuppressionScope::Line(line) => line,
            SuppressionScope::Block {
                start_line,
                end_line: _,
            } => start_line,
        }
    }

    /// Returns `true` when this suppression covers 1-based `line`.
    #[must_use]
    pub const fn covers_line(&self, line: usize) -> bool {
        match self.scope {
            SuppressionScope::Line(target) => target == line,
            SuppressionScope::Block {
                start_line,
                end_line,
            } => line >= start_line && line <= end_line,
        }
    }
}

/// Collected suppressions and parse-time directive errors for one file.
#[derive(Debug, Default)]
pub struct FileSuppressions {
    /// Valid suppression directives parsed from comments.
    pub entries: Vec<Suppression>,
    /// Diagnostics for bare directives or missing reasons.
    pub errors: Vec<Diagnostic>,
}

/// Extra comment syntax hooks supplied by dynamic Tree-sitter grammars.
#[derive(Debug, Clone, Copy, Default)]
pub struct CommentSyntax<'a> {
    /// Additional single-line comment prefixes stripped before parsing
    /// suppression directives (for example `["--"]` or `[";"]`).
    pub comment_prefixes: &'a [String],
    /// Additional Tree-sitter comment node names scanned for directives.
    pub ignored_nodes: &'a [String],
}

/// Returns `true` when `comment_text` parses as a valid native suppression
/// directive using the default prefix (`kiban-disable` or `kiban-ignore`).
#[must_use]
pub fn is_ignore_directive_comment(comment_text: &str) -> bool {
    is_ignore_directive_comment_with_prefix(comment_text, "kiban-disable")
}

/// Returns `true` when `comment_text` parses as a valid native suppression
/// directive using `prefix` (falling back to `kiban-disable` when empty) or
/// legacy `kiban-ignore`.
#[must_use]
pub fn is_ignore_directive_comment_with_prefix(comment_text: &str, prefix: &str) -> bool {
    let effective = if prefix.is_empty() { "kiban-disable" } else { prefix };
    parse_directive_text(
        comment_text,
        effective,
        EMPTY_SPAN,
        CommentSyntax::default(),
    )
    .is_some()
}

/// Scans comment nodes in `tree` using default suppression settings.
#[must_use]
pub fn collect_suppressions(path: &str, tree: &Tree, source: &[u8]) -> FileSuppressions {
    collect_suppressions_with_config(path, tree, source, &DisableConfig::default())
}

/// Scans comment nodes in `tree` using tunable [`DisableConfig`] settings.
#[must_use]
pub fn collect_suppressions_with_config(
    path: &str,
    tree: &Tree,
    source: &[u8],
    config: &DisableConfig,
) -> FileSuppressions {
    collect_suppressions_with_syntax(path, tree, source, config, CommentSyntax::default())
}

/// Scans comment nodes in `tree` using tunable [`DisableConfig`] and optional
/// dynamic grammar [`CommentSyntax`] overrides.
#[must_use]
pub fn collect_suppressions_with_syntax(
    path: &str,
    tree: &Tree,
    source: &[u8],
    config: &DisableConfig,
    syntax: CommentSyntax<'_>,
) -> FileSuppressions {
    let total_lines = source.split(|&b| b == b'\n').count().max(1);
    let prefix = if config.prefix.is_empty() { "kiban-disable" } else { config.prefix.as_str() };
    let mut state = CollectorState {
        path,
        source,
        prefix,
        config,
        raw_lines: Vec::new(),
        open_blocks: BTreeMap::new(),
        out: FileSuppressions::default(),
    };

    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_comment_node_with_syntax(node.kind(), syntax)
            && let Ok(text) = node.utf8_text(source)
            && let Some(parsed) = parse_directive_text(text, prefix, node_span(node), syntax)
        {
            state.record(node, parsed);
        }

        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                finalize_stacked_targets(state.raw_lines, &mut state.out.entries);
                close_unmatched_blocks(state.open_blocks, total_lines, &mut state.out.entries);
                return state.out;
            }
        }
    }
}

struct CollectorState<'a> {
    path: &'a str,
    source: &'a [u8],
    prefix: &'a str,
    config: &'a DisableConfig,
    raw_lines: Vec<Suppression>,
    open_blocks: BTreeMap<String, Vec<Suppression>>,
    out: FileSuppressions,
}

impl CollectorState<'_> {
    fn record(&mut self, node: tree_sitter::Node<'_>, parsed: ParsedDirective) {
        let span = node_span(node);
        let removal_edit = Some(build_safe_removal_edit(self.source, span));
        match parsed {
            ParsedDirective::BareLegacy => self.out.errors.push(Diagnostic {
                rule_id: NO_BARE_IGNORE_RULE.to_owned(),
                path: self.path.to_owned(),
                span,
                severity: Severity::Error,
                message: "kiban-ignore must name at least one rule id".to_owned(),
                note: Some("Write `kiban-ignore: <rule-id>` for each suppressed rule.".to_owned()),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            }),
            ParsedDirective::BareStructured => self.out.errors.push(Diagnostic {
                rule_id: NO_BARE_IGNORE_RULE.to_owned(),
                path: self.path.to_owned(),
                span,
                severity: Severity::Error,
                message: format!("{} must name at least one rule id", self.prefix),
                note: Some(format!(
                    "Write `{}-next-line <rule-id> -- <reason>` for each rule.",
                    self.prefix
                )),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            }),
            ParsedDirective::LegacyIds(rule_ids) => {
                let inline = line_has_code_before(self.source, node.start_byte());
                let initial_target = if inline { span.line } else { span.end_line + 1 };
                self.raw_lines.push(Suppression {
                    span,
                    scope: SuppressionScope::Line(initial_target),
                    rule_ids,
                    reason: None,
                    task: None,
                    structured: false,
                    removal_edit,
                });
            }
            ParsedDirective::NextLine(mut entry) => {
                maybe_push_missing_reason(
                    self.path,
                    entry.span,
                    entry.reason.as_deref(),
                    self.config,
                    &mut self.out.errors,
                );
                if line_has_code_before(self.source, node.start_byte()) {
                    entry.scope = SuppressionScope::Line(entry.span.line);
                }
                entry.removal_edit = removal_edit;
                self.raw_lines.push(entry);
            }
            ParsedDirective::BlockDisable(mut entry) => {
                maybe_push_missing_reason(
                    self.path,
                    entry.span,
                    entry.reason.as_deref(),
                    self.config,
                    &mut self.out.errors,
                );
                let single_rule = entry.rule_ids.len() == 1;
                entry.removal_edit = removal_edit.filter(|_| single_rule);
                let rule_ids = mem::take(&mut entry.rule_ids);
                for rule_id in rule_ids {
                    let mut block = entry.clone();
                    block.rule_ids = vec![rule_id.clone()];
                    self.open_blocks.entry(rule_id).or_default().push(block);
                }
            }
            ParsedDirective::BlockEnable { rule_ids } => self.record_block_enable(span, rule_ids),
        }
    }

    fn record_block_enable(&mut self, span: Span, rule_ids: Vec<String>) {
        for rule_id in rule_ids {
            if let Some(stack) = self.open_blocks.get_mut(&rule_id)
                && let Some(mut opened) = stack.pop()
            {
                opened.scope = SuppressionScope::Block {
                    start_line: opened.span.line,
                    end_line: span.end_line,
                };
                self.out.entries.push(opened);
            }
        }
    }
}

fn close_unmatched_blocks(
    open_blocks: BTreeMap<String, Vec<Suppression>>,
    total_lines: usize,
    entries: &mut Vec<Suppression>,
) {
    for stack in open_blocks.into_values() {
        for mut opened in stack {
            opened.scope = SuppressionScope::Block {
                start_line: opened.span.line,
                end_line: total_lines.max(opened.span.end_line),
            };
            entries.push(opened);
        }
    }
}

/// Mutes matched findings and flags unused tags with default rules.
#[must_use]
pub fn apply_suppressions(
    path: &str,
    suppressions: &FileSuppressions,
    diagnostics: Vec<Diagnostic>,
) -> Vec<Diagnostic> {
    apply_suppressions_with_config(path, suppressions, diagnostics, &DisableConfig::default())
}

/// Mutes matched findings by line or range and flags unused tags.
#[must_use]
pub fn apply_suppressions_with_config(
    path: &str,
    suppressions: &FileSuppressions,
    diagnostics: Vec<Diagnostic>,
    config: &DisableConfig,
) -> Vec<Diagnostic> {
    let mut line_lookup: BTreeMap<(usize, &str), Vec<usize>> = BTreeMap::new();
    let mut block_intervals: Vec<BlockInterval<'_>> = Vec::new();

    for (idx, entry) in suppressions.entries.iter().enumerate() {
        match entry.scope {
            SuppressionScope::Line(target_line) => {
                for rule_id in &entry.rule_ids {
                    line_lookup
                        .entry((target_line, rule_id.as_str()))
                        .or_default()
                        .push(idx);
                }
            }
            SuppressionScope::Block {
                start_line,
                end_line,
            } => {
                for rule_id in &entry.rule_ids {
                    block_intervals.push(BlockInterval {
                        lines: (start_line, end_line),
                        max_end: end_line,
                        rule_id: rule_id.as_str(),
                        entry_idx: idx,
                    });
                }
            }
        }
    }

    // Build augmented sorted interval tree by sorting on start_line and
    // recording running prefix max_end for O(log N + K) pruning.
    block_intervals.sort_unstable_by_key(|interval| interval.lines);
    let mut running_max = 0usize;
    for interval in &mut block_intervals {
        running_max = running_max.max(interval.lines.1);
        interval.max_end = running_max;
    }

    let mut used: BTreeSet<(usize, &str)> = BTreeSet::new();
    let mut kept = Vec::with_capacity(diagnostics.len() + suppressions.errors.len());

    for diag in diagnostics {
        let mut matched = false;
        let line_key = (diag.span.line, diag.rule_id.as_str());
        if let Some(indices) = line_lookup.get(&line_key) {
            matched = true;
            for &idx in indices {
                mark_used(suppressions, idx, &diag.rule_id, &mut used);
            }
        }

        let diag_start = diag.span.line;
        let diag_end = diag.span.end_line.max(diag_start);
        // Binary search the rightmost interval whose start_line <= diag_end.
        let upper = block_intervals.partition_point(|iv| iv.lines.0 <= diag_end);
        for iv in block_intervals.get(..upper).unwrap_or(&[]).iter().rev() {
            if iv.max_end < diag_start {
                break;
            }
            if iv.lines.1 >= diag_start && iv.rule_id == diag.rule_id.as_str() {
                matched = true;
                mark_used(suppressions, iv.entry_idx, &diag.rule_id, &mut used);
            }
        }

        if !matched {
            kept.push(diag);
        }
    }

    kept.extend(suppressions.errors.iter().cloned());

    for (idx, entry) in suppressions.entries.iter().enumerate() {
        let unused_severity = if entry.structured {
            audit_to_severity(config.on_unused_disable)
        } else {
            Some(Severity::Error)
        };
        let Some(severity) = unused_severity else {
            continue;
        };
        for rule_id in &entry.rule_ids {
            if !used.contains(&(idx, rule_id.as_str())) {
                let structured_prefix =
                    if config.prefix.is_empty() { "kiban-disable" } else { config.prefix.as_str() };
                let label = if entry.structured { structured_prefix } else { LEGACY_TOKEN };
                kept.push(Diagnostic {
                    rule_id: UNUSED_SUPPRESSION_RULE.to_owned(),
                    path: path.to_owned(),
                    span: entry.span,
                    severity,
                    message: format!("unused {label} for rule {rule_id:?}"),
                    note: Some("Remove stale suppressions once the finding is gone.".to_owned()),
                    fix: if entry.structured && entry.rule_ids.len() == 1 {
                        entry.removal_edit.clone()
                    } else {
                        None
                    },
                    related: Vec::new(),
                    rich_message: None,
                    rich_note: None,
                });
            }
        }
    }

    kept
}

fn mark_used<'a>(
    suppressions: &'a FileSuppressions,
    idx: usize,
    rule_id: &str,
    used: &mut BTreeSet<(usize, &'a str)>,
) {
    let Some(entry) = suppressions.entries.get(idx) else {
        return;
    };
    for candidate in &entry.rule_ids {
        if candidate == rule_id {
            used.insert((idx, candidate.as_str()));
        }
    }
}

fn maybe_push_missing_reason(
    path: &str,
    span: Span,
    reason: Option<&str>,
    config: &DisableConfig,
    errors: &mut Vec<Diagnostic>,
) {
    let has_reason = reason.is_some_and(|text| !text.trim().is_empty());
    let Some(severity) = (!has_reason)
        .then(|| audit_to_severity(config.on_missing_reason))
        .flatten()
    else {
        return;
    };
    errors.push(Diagnostic {
        rule_id: MISSING_REASON_RULE.to_owned(),
        path: path.to_owned(),
        span,
        severity,
        message: "suppression directive is missing a reason after `--`".to_owned(),
        note: Some("Add `-- <reason>` explaining why this rule is disabled here.".to_owned()),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    });
}

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}

/// Builds a safe edit that removes a comment.
/// Inserts one space when removal would glue two tokens together.
fn build_safe_removal_edit(source: &[u8], span: Span) -> TextEdit {
    let start = span.byte_start.min(source.len());
    let end = span.byte_end.min(source.len());
    let left_byte = start
        .checked_sub(1)
        .and_then(|idx| source.get(idx))
        .copied();
    let right_byte = source.get(end).copied();

    let needs_space =
        left_byte.is_some_and(is_token_glue_byte) && right_byte.is_some_and(is_token_glue_byte);

    TextEdit {
        byte_start: start,
        byte_end: end,
        replacement: if needs_space { " ".to_owned() } else { String::new() },
    }
}

const fn is_token_glue_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'_' | b'$' | b'+' | b'-' | b'*' | b'/' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|'
        )
}

struct BlockInterval<'a> {
    lines: (usize, usize),
    max_end: usize,
    rule_id: &'a str,
    entry_idx: usize,
}

enum ParsedDirective {
    BareLegacy,
    BareStructured,
    LegacyIds(Vec<String>),
    NextLine(Suppression),
    BlockDisable(Suppression),
    BlockEnable { rule_ids: Vec<String> },
}

fn is_comment_node_with_syntax(kind: &str, syntax: CommentSyntax<'_>) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "multiline_comment"
    ) || syntax.ignored_nodes.iter().any(|extra| extra == kind)
}

fn parse_directive_text(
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

fn finalize_stacked_targets(raw: Vec<Suppression>, out: &mut Vec<Suppression>) {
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
