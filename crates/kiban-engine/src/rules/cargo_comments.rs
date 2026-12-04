//! Native `rust/cargo-comments` rule for `Cargo.toml` files.
//!
//! Cargo skips `#` comments in `Cargo.toml`. Long blocks turn manifests into
//! changelogs that belong in Git or docs. Feature docs (`##` and `#!`) compile
//! into rustdoc, so this rule skips them inside feature and dependency tables.

mod scan;

use std::num::NonZeroUsize;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::Tree;
use serde::Deserialize;

use self::scan::{ScannedManifest, count_non_blank_non_doc_lines, scan_comment_lines};
use super::{pack_enabled, rule_enabled};
use crate::checks::parse_rule_config;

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

const fn default_warn_block_lines() -> usize {
    DEFAULT_WARN_BLOCK_LINES
}

const fn default_max_block_lines() -> usize {
    DEFAULT_MAX_BLOCK_LINES
}

const fn default_warn_comment_percent() -> usize {
    DEFAULT_WARN_COMMENT_PERCENT
}

const fn default_max_comment_percent() -> usize {
    DEFAULT_MAX_COMMENT_PERCENT
}

const fn default_min_lines() -> usize {
    DEFAULT_MIN_LINES
}

/// Raw configuration accepted under `configure "rust/cargo-comments" { ... }`.
///
/// Every field defaults to the house baseline when omitted. Setting a warn or
/// max field to `0` disables that threshold.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CargoCommentOptions {
    #[serde(default = "default_warn_block_lines")]
    warn_block_lines: usize,
    #[serde(default = "default_max_block_lines")]
    max_block_lines: usize,
    #[serde(default = "default_warn_comment_percent")]
    warn_comment_percent: usize,
    #[serde(default = "default_max_comment_percent")]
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

/// Validated warn/fail limit pair where `None` means the limit is off.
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
pub(super) struct CargoCommentRules(Option<CargoCommentConfig>);

impl CargoCommentRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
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

    pub(super) const fn is_active(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn check_tree(
        &self,
        path: &str,
        tree: &Tree,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        let Some(cfg) = self.0 else {
            return;
        };
        if !is_cargo_manifest(path) {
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
    let non_blank = count_non_blank_non_doc_lines(source, &scanned.doc_rows);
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

fn is_cargo_manifest(path: &str) -> bool {
    path == "Cargo.toml" || path.ends_with("/Cargo.toml")
}
