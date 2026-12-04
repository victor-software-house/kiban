//! Comment rule (`comments/no-history`) blocking history and phase notes.

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::ignore::is_ignore_directive_comment;
use kiban_syntax::{Node, node_span};
use regex::Regex;
use serde::Deserialize;

use super::{pack_enabled, rule_enabled};
use crate::checks::parse_rule_config;

/// Rule ID for historical, postmortem, and plan-phase comments.
pub const COMMENTS_NO_HISTORY_RULE: &str = "comments/no-history";

const CODE_PACKS: &[&str] = &[
    "@std/core",
    "core",
    "@std/rust",
    "@std/rust-crate",
    "@std/rust-workspace",
    "rust",
    "rust-crate",
    "rust-workspace",
    "@std/bun",
    "bun",
    "@std/go",
    "go",
    "@std/swift",
    "swift",
    "@std/shell",
    "shell",
    "@std/nix",
    "nix",
    "@std/luau",
    "luau",
];

const HISTORY_PHRASES: &[&str] = &[
    "previously ",
    "we used to ",
    "this used to ",
    "it used to ",
    "historically",
    "was removed",
    "fixed in ",
    "regression from ",
    "formerly ",
    "old implementation",
    "prior behavior",
    "prior behaviour",
    "before this fix",
    "kept for backwards compatibility",
    "kept for backward compatibility",
];

const fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentHistoryOptions {
    #[serde(default = "default_true")]
    ban_plan_phases: bool,
    #[serde(default = "default_true")]
    ban_history_phrases: bool,
    #[serde(default = "default_true")]
    ban_pr_refs: bool,
    #[serde(default)]
    allow_patterns: Vec<String>,
}

impl Default for CommentHistoryOptions {
    fn default() -> Self {
        Self {
            ban_plan_phases: true,
            ban_history_phrases: true,
            ban_pr_refs: true,
            allow_patterns: Vec::new(),
        }
    }
}

#[derive(Debug)]
struct CommentHistoryConfig {
    plan_phase_re: Option<Regex>,
    pr_ref_re: Option<Regex>,
    ban_history_phrases: bool,
    allow_patterns: Vec<Regex>,
}

/// Compiled `comments/no-history` rule state across all Tree-sitter languages.
#[derive(Debug)]
pub(super) struct CommentHistoryRules(Option<CommentHistoryConfig>);

impl CommentHistoryRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let enabled = pack_enabled(&plan.packs, CODE_PACKS)
            && rule_enabled(&plan.disabled, COMMENTS_NO_HISTORY_RULE)
            && rule_enabled(&plan.disabled, "comments:no-history");
        if !enabled {
            return Ok(Self(None));
        }

        let opts: CommentHistoryOptions = parse_rule_config(plan, COMMENTS_NO_HISTORY_RULE)?;
        let mut allow_patterns = Vec::with_capacity(opts.allow_patterns.len());
        for raw in opts.allow_patterns {
            let re = Regex::new(&raw).map_err(|err| {
                KibanError::Plan(format!(
                    "{COMMENTS_NO_HISTORY_RULE}: invalid allow_patterns regex {raw:?}: {err}"
                ))
            })?;
            allow_patterns.push(re);
        }

        let plan_phase_re = opts
            .ban_plan_phases
            .then(|| {
                Regex::new(r"(?i)\b(?:phase|step|stage|wave)\s+[0-9]+[a-z]?\b|\btrack\s+[a-z]\b")
            })
            .transpose()
            .map_err(|err| KibanError::Eval(format!("comment regex error: {err}")))?;
        let pr_ref_re = opts
            .ban_pr_refs
            .then(|| Regex::new(r"(?i)\b(?:pr|pull\s+request)\s*#[0-9]+\b"))
            .transpose()
            .map_err(|err| KibanError::Eval(format!("comment regex error: {err}")))?;

        if plan_phase_re.is_none() && pr_ref_re.is_none() && !opts.ban_history_phrases {
            return Ok(Self(None));
        }

        Ok(Self(Some(CommentHistoryConfig {
            plan_phase_re,
            pr_ref_re,
            ban_history_phrases: opts.ban_history_phrases,
            allow_patterns,
        })))
    }

    pub(super) const fn is_active(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        let Some(cfg) = &self.0 else {
            return;
        };
        if !is_comment_node(node.kind()) {
            return;
        }
        let Ok(raw) = node.utf8_text(source) else {
            return;
        };
        let body = strip_comment_prefix(raw);
        if body.is_empty() || is_ignore_directive_comment(body) {
            return;
        }
        if cfg.allow_patterns.iter().any(|re| re.is_match(body)) {
            return;
        }

        let Some(detail) = find_violation(body, cfg) else {
            return;
        };

        out.push(Diagnostic {
            rule_id: COMMENTS_NO_HISTORY_RULE.to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: format!("comment records {detail}; keep comments about current invariants"),
            note: Some(
                "State only what the current code requires; Git records history.".to_owned(),
            ),
            fix: None,
        });
    }
}

fn find_violation(body: &str, cfg: &CommentHistoryConfig) -> Option<&'static str> {
    if let Some(re) = &cfg.plan_phase_re
        && re.is_match(body)
    {
        return Some("plan phase or rollout step label");
    }
    if let Some(re) = &cfg.pr_ref_re
        && re.is_match(body)
    {
        return Some("pull request reference");
    }
    if cfg.ban_history_phrases {
        let lower = body.to_ascii_lowercase();
        if HISTORY_PHRASES.iter().any(|phrase| lower.contains(phrase)) {
            return Some("past behavior or removal history");
        }
    }
    None
}

fn is_comment_node(kind: &str) -> bool {
    matches!(
        kind,
        "line_comment" | "block_comment" | "comment" | "multiline_comment"
    )
}

fn strip_comment_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("///") {
        return rest.trim();
    }
    if let Some(rest) = trimmed.strip_prefix("//!") {
        return rest.trim();
    }
    if let Some(rest) = trimmed.strip_prefix("//") {
        return rest.trim();
    }
    if let Some(rest) = trimmed.strip_prefix("--") {
        return rest.trim();
    }
    if let Some(rest) = trimmed.strip_prefix('#') {
        return rest.trim();
    }
    if let Some(rest) = trimmed.strip_prefix("/*") {
        return rest.strip_suffix("*/").unwrap_or(rest).trim();
    }
    trimmed
}
