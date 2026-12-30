//! Inline mute comment parsing and range matching.
//!
//! Reads legacy `kiban-ignore: <rule>` tags and paired `<prefix>` /
//! `<prefix>-enable` ranges in `//`, `/* */`, `#`, and `--` comments.

mod apply;
mod parse;
#[cfg(test)]
mod tests;

use std::{collections::BTreeMap, mem};

use kiban_core::{
    diagnostic::{Diagnostic, Span, TextEdit},
    plan::{DisableConfig, Severity},
};
use tree_sitter::{Node, Tree};

pub use self::apply::{apply_suppressions, apply_suppressions_with_config};
use self::{
    apply::{build_safe_removal_edit, maybe_push_missing_reason},
    parse::{
        ParsedDirective, finalize_stacked_targets, is_comment_node_with_syntax,
        line_has_code_before, parse_directive_text,
    },
};
use crate::node_span;

pub(super) const LEGACY_TOKEN: &str = "kiban-ignore";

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
    fn record(&mut self, node: Node<'_>, parsed: ParsedDirective) {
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
