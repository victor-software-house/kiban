//! Native `rust/cargo-comments` rule for `Cargo.toml` files.
//!
//! Cargo skips `#` comments in `Cargo.toml`. Long blocks turn manifests into
//! changelogs that belong in Git or docs. Feature docs (`##` and `#!`) compile
//! into rustdoc, so this rule skips them.

use std::collections::BTreeSet;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::ignore::is_ignore_directive_comment;
use kiban_syntax::{Node, Tree, node_span};
use serde_json::Value;

use super::{pack_enabled, rule_enabled};

/// Rule ID for long comment blocks or high comment share in `Cargo.toml`.
pub const RUST_CARGO_COMMENTS_RULE: &str = "rust/cargo-comments";

const RUST_CARGO_COMMENTS_ALIAS: &str = "rust:cargo-comments";
const RUST_PACKS: &[&str] = &[
    "@std/rust",
    "@std/rust-crate",
    "@std/rust-workspace",
    "rust",
    "rust-crate",
    "rust-workspace",
];

const DEFAULT_WARN_BLOCK_LINES: usize = 6;
const DEFAULT_MAX_BLOCK_LINES: usize = 10;
const DEFAULT_WARN_COMMENT_PERCENT: usize = 40;
const DEFAULT_MAX_COMMENT_PERCENT: usize = 50;
const DEFAULT_MIN_LINES: usize = 20;

#[derive(Debug, Clone, Copy)]
pub(super) struct CargoCommentRules {
    active: bool,
    warn_block_lines: usize,
    max_block_lines: usize,
    warn_comment_percent: usize,
    max_comment_percent: usize,
    min_lines: usize,
}

impl CargoCommentRules {
    pub(super) fn from_plan(plan: &Plan) -> Self {
        let pack_on = pack_enabled(&plan.packs, RUST_PACKS);
        let enabled = pack_on
            && rule_enabled(&plan.disabled, RUST_CARGO_COMMENTS_RULE)
            && rule_enabled(&plan.disabled, RUST_CARGO_COMMENTS_ALIAS);
        if !enabled {
            return Self::disabled();
        }
        let cfg = plan
            .overrides
            .get(RUST_CARGO_COMMENTS_RULE)
            .or_else(|| plan.overrides.get(RUST_CARGO_COMMENTS_ALIAS));
        let warn_block_lines =
            read_opt_usize(cfg, "warn_block_lines").unwrap_or(DEFAULT_WARN_BLOCK_LINES);
        let max_block_lines =
            read_opt_usize(cfg, "max_block_lines").unwrap_or(DEFAULT_MAX_BLOCK_LINES);
        let warn_comment_percent =
            read_opt_usize(cfg, "warn_comment_percent").unwrap_or(DEFAULT_WARN_COMMENT_PERCENT);
        let max_comment_percent =
            read_opt_usize(cfg, "max_comment_percent").unwrap_or(DEFAULT_MAX_COMMENT_PERCENT);
        let min_lines = read_opt_usize(cfg, "min_lines").unwrap_or(DEFAULT_MIN_LINES);

        let any_limit = warn_block_lines > 0
            || max_block_lines > 0
            || warn_comment_percent > 0
            || max_comment_percent > 0;

        Self {
            active: any_limit,
            warn_block_lines,
            max_block_lines,
            warn_comment_percent,
            max_comment_percent,
            min_lines,
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn check_tree(
        &self,
        path: &str,
        tree: &Tree,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        if !self.active || !is_cargo_manifest(path) {
            return;
        }
        let scanned = scan_comment_lines(tree, source);
        self.check_blocks(path, &scanned.comment_lines, out);
        self.check_percent(path, source, &scanned, out);
    }

    const fn disabled() -> Self {
        Self {
            active: false,
            warn_block_lines: 0,
            max_block_lines: 0,
            warn_comment_percent: 0,
            max_comment_percent: 0,
            min_lines: DEFAULT_MIN_LINES,
        }
    }

    fn check_blocks(&self, path: &str, comment_lines: &[(usize, Span)], out: &mut Vec<Diagnostic>) {
        if self.warn_block_lines == 0 && self.max_block_lines == 0 {
            return;
        }
        let mut idx = 0usize;
        while idx < comment_lines.len() {
            let (start_row, first_span) = comment_lines[idx];
            let mut end = idx;
            while end + 1 < comment_lines.len()
                && comment_lines[end + 1].0 == comment_lines[end].0 + 1
            {
                end += 1;
            }
            let block_len = comment_lines[end].0 - start_row + 1;
            if self.max_block_lines > 0 && block_len > self.max_block_lines {
                out.push(Diagnostic {
                    rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
                    path: path.to_owned(),
                    span: first_span,
                    severity: Severity::Error,
                    message: format!(
                        "{path}: comment block is {block_len} lines (max {})",
                        self.max_block_lines
                    ),
                    note: Some(
                        "Keep Cargo.toml notes concise and move history or rationale to Git or docs."
                            .to_owned(),
                    ),
                    fix: None,
                });
            } else if self.warn_block_lines > 0 && block_len > self.warn_block_lines {
                out.push(Diagnostic {
                    rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
                    path: path.to_owned(),
                    span: first_span,
                    severity: Severity::Warn,
                    message: format!(
                        "{path}: comment block is {block_len} lines (warns over {}, fails over {})",
                        self.warn_block_lines, self.max_block_lines
                    ),
                    note: Some(
                        "Trim consecutive comment lines or move background notes to docs."
                            .to_owned(),
                    ),
                    fix: None,
                });
            }
            idx = end + 1;
        }
    }

    fn check_percent(
        &self,
        path: &str,
        source: &[u8],
        scanned: &ScannedManifest,
        out: &mut Vec<Diagnostic>,
    ) {
        if self.warn_comment_percent == 0 && self.max_comment_percent == 0 {
            return;
        }
        let non_blank = count_non_blank_non_doc_lines(source, &scanned.doc_rows);
        if non_blank < self.min_lines {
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

        if self.max_comment_percent > 0
            && comment_count * 100 > self.max_comment_percent * non_blank
        {
            out.push(Diagnostic {
                rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
                path: path.to_owned(),
                span: first_span,
                severity: Severity::Error,
                message: format!(
                    "{path}: {percent}% comment lines ({comment_count}/{non_blank}) exceeds max {}%",
                    self.max_comment_percent
                ),
                note: Some(
                    "Keep Cargo.toml concise and move historical notes out of the manifest."
                        .to_owned(),
                ),
                fix: None,
            });
        } else if self.warn_comment_percent > 0
            && comment_count * 100 > self.warn_comment_percent * non_blank
        {
            out.push(Diagnostic {
                rule_id: RUST_CARGO_COMMENTS_RULE.to_owned(),
                path: path.to_owned(),
                span: first_span,
                severity: Severity::Warn,
                message: format!(
                    "{path}: {percent}% comment lines ({comment_count}/{non_blank}, warns over {}%, fails over {}%)",
                    self.warn_comment_percent, self.max_comment_percent
                ),
                note: None,
                fix: None,
            });
        }
    }
}

struct ScannedManifest {
    comment_lines: Vec<(usize, Span)>,
    doc_rows: BTreeSet<usize>,
}

fn scan_comment_lines(tree: &Tree, source: &[u8]) -> ScannedManifest {
    let mut comment_lines = Vec::new();
    let mut doc_rows = BTreeSet::new();
    let mut active_table = String::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "table" => {
                active_table = table_header_name(node, source);
            }
            "table_array_element" => {
                active_table.clear();
            }
            "comment" if is_full_line_comment(node, source) => {
                let row = node.start_position().row;
                if let Ok(text) = node.utf8_text(source) {
                    let trimmed = text.trim_start();
                    let exempt_doc = is_document_features_table(&active_table)
                        && is_document_features_comment(trimmed);
                    if exempt_doc || is_ignore_directive_comment(trimmed) {
                        doc_rows.insert(row);
                    } else {
                        comment_lines.push((row, node_span(node)));
                    }
                }
            }
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                comment_lines.sort_by_key(|(row, _)| *row);
                return ScannedManifest {
                    comment_lines,
                    doc_rows,
                };
            }
        }
    }
}

fn table_header_name(table_node: Node<'_>, source: &[u8]) -> String {
    let mut cursor = table_node.walk();
    for child in table_node.children(&mut cursor) {
        if matches!(child.kind(), "bare_key" | "quoted_key" | "dotted_key")
            && let Ok(text) = child.utf8_text(source)
        {
            return text.trim().to_owned();
        }
    }
    String::new()
}

fn is_document_features_table(table: &str) -> bool {
    table == "features"
        || table == "dependencies"
        || table.starts_with("dependencies.")
        || (table.starts_with("target.")
            && (table.ends_with(".dependencies") || table.contains(".dependencies.")))
}

fn is_cargo_manifest(path: &str) -> bool {
    path == "Cargo.toml" || path.ends_with("/Cargo.toml")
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

fn count_non_blank_non_doc_lines(source: &[u8], doc_rows: &BTreeSet<usize>) -> usize {
    let text = String::from_utf8_lossy(source);
    text.lines()
        .enumerate()
        .filter(|(row, line)| !line.trim().is_empty() && !doc_rows.contains(row))
        .count()
}

fn read_opt_usize(val: Option<&Value>, key: &str) -> Option<usize> {
    val?.get(key)?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
}
