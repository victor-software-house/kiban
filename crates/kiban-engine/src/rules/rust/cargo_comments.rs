//! Native `rust/cargo-comments` rule for `Cargo.toml` files.
//!
//! Cargo skips `#` comments in `Cargo.toml`. Long blocks turn manifests into
//! changelogs that belong in Git or docs. Feature docs (`##` and `#!`) compile
//! into rustdoc, so this rule skips them inside feature and dependency tables.

use std::collections::BTreeSet;
use std::num::NonZeroUsize;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::ignore::is_ignore_directive_comment;
use kiban_syntax::{Node, Tree, node_span};
use serde::Deserialize;

use super::super::{pack_enabled, rule_enabled};
use super::RUST_PACKS;
use crate::checks::parse_rule_config;

/// Rule ID for long comment blocks or high comment share in `Cargo.toml`.
pub const RUST_CARGO_COMMENTS_RULE: &str = "rust/cargo-comments";

const RUST_CARGO_COMMENTS_ALIAS: &str = "rust:cargo-comments";
const DEFAULT_WARN_BLOCK_LINES: usize = 6;
const DEFAULT_MAX_BLOCK_LINES: usize = 10;
const DEFAULT_WARN_COMMENT_PERCENT: usize = 40;
const DEFAULT_MAX_COMMENT_PERCENT: usize = 50;
const DEFAULT_MIN_LINES: usize = 20;

const fn default_warn_block() -> usize {
    DEFAULT_WARN_BLOCK_LINES
}
const fn default_max_block() -> usize {
    DEFAULT_MAX_BLOCK_LINES
}
const fn default_warn_percent() -> usize {
    DEFAULT_WARN_COMMENT_PERCENT
}
const fn default_max_percent() -> usize {
    DEFAULT_MAX_COMMENT_PERCENT
}
const fn default_min_lines() -> usize {
    DEFAULT_MIN_LINES
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CargoCommentOptions {
    #[serde(default = "default_warn_block")]
    warn_block_lines: usize,
    #[serde(default = "default_max_block")]
    max_block_lines: usize,
    #[serde(default = "default_warn_percent")]
    warn_comment_percent: usize,
    #[serde(default = "default_max_percent")]
    max_comment_percent: usize,
    #[serde(default = "default_min_lines")]
    min_lines: usize,
}

impl Default for CargoCommentOptions {
    fn default() -> Self {
        Self {
            warn_block_lines: DEFAULT_WARN_BLOCK_LINES,
            max_block_lines: DEFAULT_MAX_BLOCK_LINES,
            warn_comment_percent: DEFAULT_WARN_COMMENT_PERCENT,
            max_comment_percent: DEFAULT_MAX_COMMENT_PERCENT,
            min_lines: DEFAULT_MIN_LINES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ThresholdPair {
    warn: Option<NonZeroUsize>,
    fail: Option<NonZeroUsize>,
}

impl ThresholdPair {
    fn from_limits(
        warn_key: &str,
        fail_key: &str,
        warn: usize,
        fail: usize,
        upper_bound: Option<usize>,
    ) -> Result<Self, KibanError> {
        if let Some(bound) = upper_bound {
            if warn > bound {
                return Err(KibanError::Plan(format!(
                    "{RUST_CARGO_COMMENTS_RULE}: {warn_key} ({warn}) must be at most {bound}"
                )));
            }
            if fail > bound {
                return Err(KibanError::Plan(format!(
                    "{RUST_CARGO_COMMENTS_RULE}: {fail_key} ({fail}) must be at most {bound}"
                )));
            }
        }
        let warn = NonZeroUsize::new(warn);
        let fail = NonZeroUsize::new(fail);
        if let (Some(warn_limit), Some(fail_limit)) = (warn, fail)
            && fail_limit < warn_limit
        {
            return Err(KibanError::Plan(format!(
                "{RUST_CARGO_COMMENTS_RULE}: {fail_key} ({fail_limit}) must be at least {warn_key} ({warn_limit})"
            )));
        }
        Ok(Self { warn, fail })
    }

    const fn is_enabled(self) -> bool {
        self.warn.is_some() || self.fail.is_some()
    }
}

#[derive(Debug, Clone, Copy)]
struct CargoCommentConfig {
    block: ThresholdPair,
    percent: ThresholdPair,
    min_lines: usize,
}

/// Compiled `rust/cargo-comments` rule state.
///
/// Stores `Some(config)` only when the rule is active and at least one limit is
/// enabled.
#[derive(Debug, Clone, Copy)]
pub(in crate::rules) struct CargoCommentRules(Option<CargoCommentConfig>);

impl CargoCommentRules {
    pub(in crate::rules) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let enabled = pack_enabled(&plan.packs, RUST_PACKS)
            && rule_enabled(&plan.disabled, RUST_CARGO_COMMENTS_RULE)
            && rule_enabled(&plan.disabled, RUST_CARGO_COMMENTS_ALIAS);
        if !enabled {
            return Ok(Self(None));
        }

        let opts: CargoCommentOptions = parse_rule_config(plan, RUST_CARGO_COMMENTS_RULE)?;
        let block = ThresholdPair::from_limits(
            "warn_block_lines",
            "max_block_lines",
            opts.warn_block_lines,
            opts.max_block_lines,
            None,
        )?;
        let percent = ThresholdPair::from_limits(
            "warn_comment_percent",
            "max_comment_percent",
            opts.warn_comment_percent,
            opts.max_comment_percent,
            Some(100),
        )?;

        if !block.is_enabled() && !percent.is_enabled() {
            return Ok(Self(None));
        }

        Ok(Self(Some(CargoCommentConfig {
            block,
            percent,
            min_lines: opts.min_lines,
        })))
    }

    pub(in crate::rules) const fn is_active(&self) -> bool {
        self.0.is_some()
    }

    pub(in crate::rules) fn check_tree(
        &self,
        path: &str,
        tree: &Tree,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        let Some(cfg) = self.0 else {
            return;
        };
        if !(path == "Cargo.toml" || path.ends_with("/Cargo.toml")) {
            return;
        }
        let scanned = scan_comment_lines(tree, source);
        check_blocks(cfg.block, path, &scanned.comment_lines, out);
        check_percent(cfg, path, source, &scanned, out);
    }
}

fn check_blocks(
    limits: ThresholdPair,
    path: &str,
    comment_lines: &[(usize, Span)],
    out: &mut Vec<Diagnostic>,
) {
    if !limits.is_enabled() {
        return;
    }
    let mut idx = 0usize;
    while idx < comment_lines.len() {
        let (start_row, first_span) = comment_lines[idx];
        let mut end = idx;
        while end + 1 < comment_lines.len() && comment_lines[end + 1].0 == comment_lines[end].0 + 1
        {
            end += 1;
        }
        let block_len = comment_lines[end].0 - start_row + 1;
        if let Some(fail_limit) = limits.fail
            && block_len > fail_limit.get()
        {
            out.push(Diagnostic {
                rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
                path: path.to_owned(),
                span: first_span,
                severity: Severity::Error,
                message: format!("{path}: comment block is {block_len} lines (max {fail_limit})"),
                note: Some(
                    "Keep Cargo.toml notes concise and move history or rationale to Git or docs."
                        .to_owned(),
                ),
                fix: None,
            });
        } else if let Some(warn_limit) = limits.warn
            && block_len > warn_limit.get()
        {
            let suffix = limits.fail.map_or_else(
                || format!("warns over {warn_limit}"),
                |fail_limit| format!("warns over {warn_limit}, fails over {fail_limit}"),
            );
            out.push(Diagnostic {
                rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
                path: path.to_owned(),
                span: first_span,
                severity: Severity::Warn,
                message: format!("{path}: comment block is {block_len} lines ({suffix})"),
                note: Some(
                    "Trim consecutive comment lines or move background notes to docs.".to_owned(),
                ),
                fix: None,
            });
        }
        idx = end + 1;
    }
}

fn check_percent(
    cfg: CargoCommentConfig,
    path: &str,
    source: &[u8],
    scanned: &ScannedManifest,
    out: &mut Vec<Diagnostic>,
) {
    if !cfg.percent.is_enabled() {
        return;
    }
    let text = String::from_utf8_lossy(source);
    let non_blank = text
        .lines()
        .enumerate()
        .filter(|(row, line)| !line.trim().is_empty() && !scanned.doc_rows.contains(row))
        .count();
    if non_blank < cfg.min_lines {
        return;
    }
    let comment_count = scanned.comment_lines.len();
    let percent = (comment_count * 100) / non_blank;
    let first_span = scanned.comment_lines.first().map_or(
        Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        },
        |(_, span)| *span,
    );

    if let Some(fail_limit) = cfg.percent.fail
        && comment_count * 100 > fail_limit.get() * non_blank
    {
        out.push(Diagnostic {
            rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
            path: path.to_owned(),
            span: first_span,
            severity: Severity::Error,
            message: format!(
                "{path}: {percent}% comment lines ({comment_count}/{non_blank}) exceeds max {fail_limit}%"
            ),
            note: Some(
                "Keep Cargo.toml concise and move historical notes out of the manifest."
                    .to_owned(),
            ),
            fix: None,
        });
    } else if let Some(warn_limit) = cfg.percent.warn
        && comment_count * 100 > warn_limit.get() * non_blank
    {
        let suffix = cfg.percent.fail.map_or_else(
            || format!("warns over {warn_limit}%"),
            |fail_limit| format!("warns over {warn_limit}%, fails over {fail_limit}%"),
        );
        out.push(Diagnostic {
            rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
            path: path.to_owned(),
            span: first_span,
            severity: Severity::Warn,
            message: format!(
                "{path}: {percent}% comment lines ({comment_count}/{non_blank}, {suffix})"
            ),
            note: None,
            fix: None,
        });
    }
}

struct ScannedManifest {
    comment_lines: Vec<(usize, Span)>,
    doc_rows: BTreeSet<usize>,
}

struct RawComment {
    row: usize,
    span: Span,
    is_doc_marker: bool,
    is_ignore: bool,
}

fn scan_comment_lines(tree: &Tree, source: &[u8]) -> ScannedManifest {
    let mut headers: Vec<(usize, Vec<String>)> = Vec::new();
    let mut raw_comments: Vec<RawComment> = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "table" => headers.push((
                node.start_position().row,
                table_header_segments(node, source),
            )),
            "table_array_element" => headers.push((node.start_position().row, Vec::new())),
            "comment" if is_full_line_comment(node, source) => {
                if let Ok(text) = node.utf8_text(source) {
                    let trimmed = text.trim_start();
                    raw_comments.push(RawComment {
                        row: node.start_position().row,
                        span: node_span(node),
                        is_doc_marker: is_document_features_comment(trimmed),
                        is_ignore: is_ignore_directive_comment(trimmed),
                    });
                }
            }
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return classify_comments(&mut headers, &mut raw_comments);
            }
        }
    }
}

fn classify_comments(
    headers: &mut [(usize, Vec<String>)],
    raw_comments: &mut [RawComment],
) -> ScannedManifest {
    headers.sort_by_key(|(row, _)| *row);
    raw_comments.sort_by_key(|item| item.row);

    let mut preceding_doc_rows = BTreeSet::new();
    let mut idx = 0usize;
    while idx < raw_comments.len() {
        if !raw_comments[idx].is_doc_marker {
            idx += 1;
            continue;
        }
        let mut end = idx;
        while end + 1 < raw_comments.len()
            && raw_comments[end + 1].is_doc_marker
            && raw_comments[end + 1].row == raw_comments[end].row + 1
        {
            end += 1;
        }
        let next_row = raw_comments[end].row + 1;
        if let Ok(pos) = headers.binary_search_by_key(&next_row, |(row, _)| *row)
            && is_document_features_table(&headers[pos].1)
        {
            for item in &raw_comments[idx..=end] {
                preceding_doc_rows.insert(item.row);
            }
        }
        idx = end + 1;
    }

    let mut comment_lines = Vec::new();
    let mut doc_rows = BTreeSet::new();
    for item in raw_comments.iter() {
        let header_pos = headers.partition_point(|(header_row, _)| *header_row <= item.row);
        let in_doc_table = header_pos
            .checked_sub(1)
            .is_some_and(|pos| is_document_features_table(&headers[pos].1));
        let exempt_doc =
            item.is_doc_marker && (in_doc_table || preceding_doc_rows.contains(&item.row));
        if exempt_doc || item.is_ignore {
            doc_rows.insert(item.row);
        } else {
            comment_lines.push((item.row, item.span));
        }
    }

    ScannedManifest {
        comment_lines,
        doc_rows,
    }
}

fn table_header_segments(table_node: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut cursor = table_node.walk();
    for child in table_node.children(&mut cursor) {
        if matches!(child.kind(), "bare_key" | "quoted_key" | "dotted_key") {
            let mut segments = Vec::new();
            collect_key_segments(child, source, &mut segments);
            return segments;
        }
    }
    Vec::new()
}

fn collect_key_segments(node: Node<'_>, source: &[u8], out: &mut Vec<String>) {
    match node.kind() {
        "bare_key" => {
            if let Ok(text) = node.utf8_text(source) {
                out.push(text.trim().to_owned());
            }
        }
        "quoted_key" => {
            if let Ok(text) = node.utf8_text(source) {
                let trimmed = text.trim();
                let unquoted = trimmed
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                    .or_else(|| {
                        trimmed
                            .strip_prefix('\'')
                            .and_then(|rest| rest.strip_suffix('\''))
                    })
                    .unwrap_or(trimmed);
                out.push(unquoted.to_owned());
            }
        }
        "dotted_key" => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_key_segments(child, source, out);
            }
        }
        _ => {}
    }
}

fn is_document_features_table(segments: &[String]) -> bool {
    let first = segments.first().map(String::as_str);
    let third = segments.get(2).map(String::as_str);
    (segments.len() == 1 && first == Some("features"))
        || first == Some("dependencies")
        || (first == Some("target") && third == Some("dependencies"))
}

fn is_full_line_comment(node: Node<'_>, source: &[u8]) -> bool {
    let start = node.start_byte().min(source.len());
    let line_start = source[..start]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |pos| pos + 1);
    source[line_start..start]
        .iter()
        .all(|b| matches!(b, b' ' | b'\t'))
}

fn is_document_features_comment(trimmed: &str) -> bool {
    trimmed == "##" || trimmed.starts_with("## ") || trimmed == "#!" || trimmed.starts_with("#! ")
}
