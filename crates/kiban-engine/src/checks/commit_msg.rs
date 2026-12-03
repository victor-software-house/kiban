//! Native Conventional Commits validator (`git/commit-msg`), replacing
//! `committed`.

use std::collections::BTreeSet;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::plan::{Plan, Severity};
use serde_json::Value;

use super::lookup_override;

/// Rule ID emitted by native commit message validation.
pub const COMMIT_MSG_RULE: &str = "git/commit-msg";

const DEFAULT_TYPES: &[&str] = &[
    "feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert",
];

// Non-imperative lead verbs frequently caught by `committed`'s
// `imperative_subject = true` check (past tense, -ing, third-person -s).
const NON_IMPERATIVE_LEADS: &[&str] = &[
    "added",
    "adding",
    "adds",
    "adjusted",
    "adjusting",
    "adjusts",
    "aligned",
    "aligning",
    "aligns",
    "allowed",
    "allowing",
    "allows",
    "applied",
    "applying",
    "applies",
    "avoided",
    "avoiding",
    "avoids",
    "blocked",
    "blocking",
    "blocks",
    "broke",
    "breaking",
    "breaks",
    "built",
    "building",
    "builds",
    "bumped",
    "bumping",
    "bumps",
    "cached",
    "caching",
    "caches",
    "changed",
    "changing",
    "changes",
    "checked",
    "checking",
    "checks",
    "cleaned",
    "cleaning",
    "cleans",
    "closed",
    "closing",
    "closes",
    "configured",
    "configuring",
    "configures",
    "converted",
    "converting",
    "converts",
    "copied",
    "copying",
    "copies",
    "corrected",
    "correcting",
    "corrects",
    "created",
    "creating",
    "creates",
    "deleted",
    "deleting",
    "deletes",
    "deprecated",
    "deprecating",
    "deprecates",
    "disabled",
    "disabling",
    "disables",
    "documented",
    "documenting",
    "documents",
    "dropped",
    "dropping",
    "drops",
    "enabled",
    "enabling",
    "enables",
    "enforced",
    "enforcing",
    "enforces",
    "ensured",
    "ensuring",
    "ensures",
    "excluded",
    "excluding",
    "excludes",
    "expanded",
    "expanding",
    "expands",
    "exposed",
    "exposing",
    "exposes",
    "extracted",
    "extracting",
    "extracts",
    "fixed",
    "fixing",
    "fixes",
    "formatted",
    "formatting",
    "formats",
    "guarded",
    "guarding",
    "guards",
    "handled",
    "handling",
    "handles",
    "ignored",
    "ignoring",
    "ignores",
    "implemented",
    "implementing",
    "implements",
    "improved",
    "improving",
    "improves",
    "included",
    "including",
    "includes",
    "initialized",
    "initializing",
    "initializes",
    "inlined",
    "inlining",
    "inlines",
    "installed",
    "installing",
    "installs",
    "introduced",
    "introducing",
    "introduces",
    "kept",
    "keeping",
    "keeps",
    "limited",
    "limiting",
    "limits",
    "linked",
    "linking",
    "links",
    "loaded",
    "loading",
    "loads",
    "logged",
    "logging",
    "logs",
    "made",
    "making",
    "makes",
    "mapped",
    "mapping",
    "maps",
    "merged",
    "merging",
    "merges",
    "migrated",
    "migrating",
    "migrates",
    "moved",
    "moving",
    "moves",
    "normalized",
    "normalizing",
    "normalizes",
    "optimized",
    "optimizing",
    "optimizes",
    "parsed",
    "parsing",
    "parses",
    "passed",
    "passing",
    "passes",
    "pinned",
    "pinning",
    "pins",
    "ported",
    "porting",
    "ports",
    "prevented",
    "preventing",
    "prevents",
    "printed",
    "printing",
    "prints",
    "pruned",
    "pruning",
    "prunes",
    "published",
    "publishing",
    "publishes",
    "rebased",
    "rebasing",
    "rebases",
    "recorded",
    "recording",
    "records",
    "reduced",
    "reducing",
    "reduces",
    "refactored",
    "refactoring",
    "refactors",
    "rejected",
    "rejecting",
    "rejects",
    "released",
    "releasing",
    "releases",
    "removed",
    "removing",
    "removes",
    "renamed",
    "renaming",
    "renames",
    "reordered",
    "reordering",
    "reorders",
    "replaced",
    "replacing",
    "replaces",
    "reported",
    "reporting",
    "reports",
    "required",
    "requiring",
    "requires",
    "resolved",
    "resolving",
    "resolves",
    "restored",
    "restoring",
    "restores",
    "retired",
    "retiring",
    "retires",
    "returned",
    "returning",
    "returns",
    "reverted",
    "reverting",
    "reverts",
    "rewrote",
    "rewriting",
    "rewrites",
    "ran",
    "running",
    "runs",
    "saved",
    "saving",
    "saves",
    "scanned",
    "scanning",
    "scans",
    "sent",
    "sending",
    "sends",
    "setting",
    "sets",
    "shipped",
    "shipping",
    "ships",
    "simplified",
    "simplifying",
    "simplifies",
    "skipped",
    "skipping",
    "skips",
    "sorted",
    "sorting",
    "sorts",
    "splitting",
    "splits",
    "started",
    "starting",
    "starts",
    "stopped",
    "stopping",
    "stops",
    "stored",
    "storing",
    "stores",
    "stripped",
    "stripping",
    "strips",
    "supported",
    "supporting",
    "supports",
    "switched",
    "switching",
    "switches",
    "synced",
    "syncing",
    "syncs",
    "tagged",
    "tagging",
    "tags",
    "tested",
    "testing",
    "tests",
    "tightened",
    "tightening",
    "tightens",
    "tracked",
    "tracking",
    "tracks",
    "trimmed",
    "trimming",
    "trims",
    "unwrapped",
    "unwrapping",
    "unwraps",
    "updated",
    "updating",
    "updates",
    "upgraded",
    "upgrading",
    "upgrades",
    "used",
    "using",
    "uses",
    "validated",
    "validating",
    "validates",
    "verified",
    "verifying",
    "verifies",
    "wired",
    "wiring",
    "wires",
    "wrapped",
    "wrapping",
    "wraps",
    "wrote",
    "writing",
    "writes",
];

/// Subject style for commit checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitStyle {
    /// Require `<type>[(scope)][!]: <text>`.
    Conventional,
    /// Allow plain subjects with no type prefix.
    Freeform,
}

/// First-letter case for the subject text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectCase {
    /// Subject text must start in lower case.
    Lowercase,
    /// Subject text must start in upper case.
    Capitalized,
}

/// On/off switch for one commit rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleSwitch {
    /// Run this rule.
    Enabled,
    /// Skip this rule.
    Disabled,
}

/// Settings matching `committed.toml` defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitMsgConfig {
    /// Subject prefix style.
    pub style: CommitStyle,
    /// Case rule for the first letter.
    pub subject_case: SubjectCase,
    /// Max length of the subject line.
    pub subject_length: usize,
    /// Ban end marks like `.` on the subject line.
    pub subject_not_punctuated: RuleSwitch,
    /// Ban past or `-ing` lead verbs in the subject.
    pub imperative_subject: RuleSwitch,
    /// Ban `fixup!`, `squash!`, and `amend!` commits.
    pub no_fixup: RuleSwitch,
    /// Ban `WIP` subjects.
    pub no_wip: RuleSwitch,
    /// Max length of body lines (`0` turns off).
    pub line_length: usize,
    /// Allowed commit types.
    pub allowed_prefixes: BTreeSet<String>,
    /// Allow `Merge ...` commits.
    pub merge_commit: RuleSwitch,
}

impl Default for CommitMsgConfig {
    fn default() -> Self {
        Self {
            style: CommitStyle::Conventional,
            subject_case: SubjectCase::Lowercase,
            subject_length: 72,
            subject_not_punctuated: RuleSwitch::Enabled,
            imperative_subject: RuleSwitch::Enabled,
            no_fixup: RuleSwitch::Enabled,
            no_wip: RuleSwitch::Enabled,
            line_length: 72,
            allowed_prefixes: DEFAULT_TYPES.iter().map(|t| (*t).to_owned()).collect(),
            merge_commit: RuleSwitch::Enabled,
        }
    }
}

impl CommitMsgConfig {
    /// Builds commit check settings from a [`Plan`].
    #[must_use]
    pub fn from_plan(plan: &Plan) -> Self {
        let mut cfg = Self::default();
        let Some(val) = lookup_override(plan, COMMIT_MSG_RULE) else {
            return cfg;
        };
        if let Some(style) = val.get("style").and_then(Value::as_str) {
            cfg.style = if style == "conventional" {
                CommitStyle::Conventional
            } else {
                CommitStyle::Freeform
            };
        }
        if let Some(cap) = val.get("subject_capitalized").and_then(Value::as_bool) {
            cfg.subject_case = if cap {
                SubjectCase::Capitalized
            } else {
                SubjectCase::Lowercase
            };
        }
        apply_usize(val, "subject_length", &mut cfg.subject_length);
        apply_switch(
            val,
            "subject_not_punctuated",
            &mut cfg.subject_not_punctuated,
        );
        apply_switch(val, "imperative_subject", &mut cfg.imperative_subject);
        apply_switch(val, "no_fixup", &mut cfg.no_fixup);
        apply_switch(val, "no_wip", &mut cfg.no_wip);
        apply_usize(val, "line_length", &mut cfg.line_length);
        apply_switch(val, "merge_commit", &mut cfg.merge_commit);
        if let Some(arr) = val.get("allowed_types").and_then(Value::as_array) {
            let parsed: BTreeSet<String> = arr
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect();
            if !parsed.is_empty() {
                cfg.allowed_prefixes = parsed;
            }
        }
        cfg
    }
}

/// Checks one commit text with `cfg` and tags findings with `label`.
#[must_use]
pub fn validate_commit_message(
    label: &str,
    raw_message: &str,
    cfg: &CommitMsgConfig,
) -> Vec<Diagnostic> {
    let lines = strip_git_comments(raw_message);
    let mut out = Vec::new();

    let Some(subject) = lines.first().map(String::as_str) else {
        out.push(commit_diag(
            label,
            1,
            "commit message must not be empty".to_owned(),
        ));
        return out;
    };

    if subject.trim().is_empty() {
        out.push(commit_diag(
            label,
            1,
            "commit subject must not be empty".to_owned(),
        ));
        return out;
    }

    if cfg.merge_commit == RuleSwitch::Enabled && is_merge_subject(subject) {
        return out;
    }

    if cfg.no_fixup == RuleSwitch::Enabled && is_fixup_subject(subject) {
        out.push(commit_diag(
            label,
            1,
            "fixup, squash, and amend commits are not allowed".to_owned(),
        ));
        return out;
    }

    if cfg.no_wip == RuleSwitch::Enabled && is_wip_subject(subject) {
        out.push(commit_diag(
            label,
            1,
            "WIP commits are not allowed".to_owned(),
        ));
    }

    let subject_len = subject.chars().count();
    if cfg.subject_length > 0 && subject_len > cfg.subject_length {
        out.push(commit_diag(
            label,
            1,
            format!(
                "subject is too long: {subject_len} exceeds the max length of {}",
                cfg.subject_length
            ),
        ));
    }

    let description = if cfg.style == CommitStyle::Conventional {
        validate_conventional_header(label, subject, cfg, &mut out)
    } else {
        Some(subject)
    };

    if let Some(desc) = description {
        if cfg.no_wip == RuleSwitch::Enabled && !is_wip_subject(subject) && is_wip_subject(desc) {
            out.push(commit_diag(
                label,
                1,
                "WIP commits are not allowed".to_owned(),
            ));
        }
        validate_subject_description(label, desc, cfg, &mut out);
    }

    validate_body(label, &lines, cfg, &mut out);
    out
}

fn validate_conventional_header<'a>(
    label: &str,
    subject: &'a str,
    cfg: &CommitMsgConfig,
    out: &mut Vec<Diagnostic>,
) -> Option<&'a str> {
    let Some((prefix, raw_desc)) = subject.split_once(':') else {
        out.push(commit_diag(
            label,
            1,
            "subject must follow Conventional Commits: <type>[(scope)]: <description>".to_owned(),
        ));
        return None;
    };

    let Some(desc) = raw_desc.strip_prefix(' ') else {
        out.push(commit_diag(
            label,
            1,
            "subject must have a single space after ':'".to_owned(),
        ));
        return None;
    };
    if desc.is_empty() || desc.starts_with(' ') {
        out.push(commit_diag(
            label,
            1,
            "subject description must not be empty or start with extra spaces".to_owned(),
        ));
        return None;
    }

    let header = prefix.strip_suffix('!').unwrap_or(prefix);
    let (commit_type, scope) = if let Some(open) = header.find('(') {
        if !header.ends_with(')') {
            out.push(commit_diag(
                label,
                1,
                "commit scope must close with ')'".to_owned(),
            ));
            return None;
        }
        (&header[..open], Some(&header[open + 1..header.len() - 1]))
    } else {
        (header, None)
    };

    if !cfg.allowed_prefixes.contains(commit_type) {
        out.push(commit_diag(
            label,
            1,
            format!("commit type {commit_type:?} is not allowed"),
        ));
    }

    if let Some(scope_str) = scope
        && scope_str.trim().is_empty()
    {
        out.push(commit_diag(
            label,
            1,
            "commit scope must not be empty".to_owned(),
        ));
    }

    Some(desc)
}

fn validate_subject_description(
    label: &str,
    desc: &str,
    cfg: &CommitMsgConfig,
    out: &mut Vec<Diagnostic>,
) {
    if let Some(first) = desc.chars().next() {
        if cfg.subject_case == SubjectCase::Capitalized && first.is_lowercase() {
            out.push(commit_diag(
                label,
                1,
                "subject description must start with a capital letter".to_owned(),
            ));
        } else if cfg.subject_case == SubjectCase::Lowercase && first.is_uppercase() {
            out.push(commit_diag(
                label,
                1,
                "subject description must not be capitalized".to_owned(),
            ));
        }
    }

    if cfg.subject_not_punctuated == RuleSwitch::Enabled
        && desc
            .chars()
            .last()
            .is_some_and(|ch| matches!(ch, '.' | '!' | '?' | ':' | ';'))
    {
        out.push(commit_diag(
            label,
            1,
            "subject must not end with punctuation".to_owned(),
        ));
    }

    if cfg.imperative_subject == RuleSwitch::Enabled
        && let Some(first_word) = desc.split_whitespace().next()
    {
        let lower = first_word.to_ascii_lowercase();
        if NON_IMPERATIVE_LEADS.contains(&lower.as_str()) {
            out.push(commit_diag(
                label,
                1,
                format!("subject must use imperative mood, not {first_word:?}"),
            ));
        }
    }
}

fn validate_body(label: &str, lines: &[String], cfg: &CommitMsgConfig, out: &mut Vec<Diagnostic>) {
    if lines.len() >= 2 && !lines[1].trim().is_empty() {
        out.push(commit_diag(
            label,
            2,
            "subject and body must be separated by a blank line".to_owned(),
        ));
    }
    if cfg.line_length == 0 {
        return;
    }
    for (idx, line) in lines.iter().enumerate().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || is_exempt_body_line(trimmed) {
            continue;
        }
        let len = line.chars().count();
        if len > cfg.line_length {
            out.push(commit_diag(
                label,
                idx + 1,
                format!(
                    "line is too long: {len} exceeds the max length of {}",
                    cfg.line_length
                ),
            ));
        }
    }
}

fn strip_git_comments(raw: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in raw.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with("# ------------------------ >8 ------------------------") {
            break;
        }
        if line.starts_with('#') {
            continue;
        }
        lines.push(line.to_owned());
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines
}

fn is_merge_subject(subject: &str) -> bool {
    subject.starts_with("Merge pull request ")
        || subject.starts_with("Merge branch ")
        || subject.starts_with("Merge remote-tracking branch ")
        || subject.starts_with("Merge tag ")
        || subject.starts_with("Merge commit ")
}

fn is_fixup_subject(subject: &str) -> bool {
    subject.starts_with("fixup!") || subject.starts_with("squash!") || subject.starts_with("amend!")
}

fn is_wip_subject(subject: &str) -> bool {
    let upper = subject.trim().to_ascii_uppercase();
    upper == "WIP"
        || upper.starts_with("WIP:")
        || upper.starts_with("WIP ")
        || upper.starts_with("[WIP]")
}

fn is_exempt_body_line(trimmed: &str) -> bool {
    if trimmed.contains("http://") || trimmed.contains("https://") {
        return true;
    }
    if let Some((key, _)) = trimmed.split_once(": ")
        && !key.is_empty()
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && key.contains('-')
    {
        return true;
    }
    false
}

fn commit_diag(label: &str, line: usize, message: String) -> Diagnostic {
    Diagnostic {
        rule_id: COMMIT_MSG_RULE.to_owned(),
        path: label.to_owned(),
        span: Span {
            line,
            column: 1,
            end_line: line,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        },
        severity: Severity::Error,
        message,
        note: None,
        fix: None,
    }
}

fn apply_switch(val: &Value, key: &str, slot: &mut RuleSwitch) {
    if let Some(enabled) = val.get(key).and_then(Value::as_bool) {
        *slot = if enabled {
            RuleSwitch::Enabled
        } else {
            RuleSwitch::Disabled
        };
    }
}

fn apply_usize(val: &Value, key: &str, slot: &mut usize) {
    if let Some(n) = val
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
    {
        *slot = n;
    }
}
