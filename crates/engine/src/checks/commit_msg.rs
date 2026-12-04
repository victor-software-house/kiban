//! Native Conventional Commits validator (`git/commit-msg`), replacing
//! `committed`.

mod verbs;

use std::collections::BTreeSet;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use serde::{Deserialize, Deserializer};

use self::verbs::NON_IMPERATIVE_LEADS;
use super::parse_rule_config;

/// Rule ID emitted by native commit message validation.
pub const COMMIT_MSG_RULE: &str = "git/commit-msg";

const DEFAULT_TYPES: &[&str] = &[
    "feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert",
];

/// Controls whether lines starting with `#` are treated as Git editor comments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentHandling {
    /// Strip Git comment lines and scissors blocks (for `COMMIT_EDITMSG`).
    Strip,
    /// Keep `#` lines as-is (for committed messages read via `git log`).
    Keep,
}

/// Subject style for commit checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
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

fn deserialize_opt_switch<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<RuleSwitch>, D::Error> {
    let raw = Option::<bool>::deserialize(deserializer)?;
    Ok(raw.map(|enabled| if enabled { RuleSwitch::Enabled } else { RuleSwitch::Disabled }))
}

fn deserialize_opt_case<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SubjectCase>, D::Error> {
    let raw = Option::<bool>::deserialize(deserializer)?;
    Ok(raw.map(|cap| if cap { SubjectCase::Capitalized } else { SubjectCase::Lowercase }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitMsgOptions {
    style: Option<CommitStyle>,
    #[serde(default, deserialize_with = "deserialize_opt_case")]
    subject_capitalized: Option<SubjectCase>,
    subject_length: Option<usize>,
    #[serde(default, deserialize_with = "deserialize_opt_switch")]
    subject_not_punctuated: Option<RuleSwitch>,
    #[serde(default, deserialize_with = "deserialize_opt_switch")]
    imperative_subject: Option<RuleSwitch>,
    #[serde(default, deserialize_with = "deserialize_opt_switch")]
    no_fixup: Option<RuleSwitch>,
    #[serde(default, deserialize_with = "deserialize_opt_switch")]
    no_wip: Option<RuleSwitch>,
    line_length: Option<usize>,
    #[serde(default, deserialize_with = "deserialize_opt_switch")]
    merge_commit: Option<RuleSwitch>,
    #[serde(rename = "allowed_types")]
    allowed_prefixes: Option<Vec<String>>,
}

impl CommitMsgConfig {
    /// Builds commit check settings from a [`Plan`].
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Plan`] when `configure "git/commit-msg"`
    /// contains unknown fields or values of the wrong type.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let mut cfg = Self::default();
        let opts: CommitMsgOptions = parse_rule_config(plan, COMMIT_MSG_RULE)?;
        if let Some(style) = opts.style {
            cfg.style = style;
        }
        if let Some(subject_case) = opts.subject_capitalized {
            cfg.subject_case = subject_case;
        }
        if let Some(len) = opts.subject_length {
            cfg.subject_length = len;
        }
        if let Some(switch) = opts.subject_not_punctuated {
            cfg.subject_not_punctuated = switch;
        }
        if let Some(switch) = opts.imperative_subject {
            cfg.imperative_subject = switch;
        }
        if let Some(switch) = opts.no_fixup {
            cfg.no_fixup = switch;
        }
        if let Some(switch) = opts.no_wip {
            cfg.no_wip = switch;
        }
        if let Some(len) = opts.line_length {
            cfg.line_length = len;
        }
        if let Some(switch) = opts.merge_commit {
            cfg.merge_commit = switch;
        }
        if let Some(prefixes) = opts.allowed_prefixes
            && !prefixes.is_empty()
        {
            cfg.allowed_prefixes = prefixes.into_iter().collect();
        }
        Ok(cfg)
    }
}

/// Checks one commit text with `cfg` (stripping Git `#` editor comments) and
/// tags findings with `label`.
#[must_use]
pub fn validate_commit_message(
    label: &str,
    raw_message: &str,
    cfg: &CommitMsgConfig,
) -> Vec<Diagnostic> {
    validate_commit_message_with_mode(label, raw_message, cfg, CommentHandling::Strip)
}

/// Checks one commit text with `cfg` and explicit `#`-line handling, tagging
/// findings with `label`.
#[must_use]
pub fn validate_commit_message_with_mode(
    label: &str,
    raw_message: &str,
    cfg: &CommitMsgConfig,
    comments: CommentHandling,
) -> Vec<Diagnostic> {
    let lines = normalize_commit_lines(raw_message, comments);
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
        match cfg.subject_case {
            SubjectCase::Capitalized if first.is_lowercase() => {
                out.push(commit_diag(
                    label,
                    1,
                    "subject description must start with a capital letter".to_owned(),
                ));
            }
            SubjectCase::Lowercase if first.is_uppercase() => {
                out.push(commit_diag(
                    label,
                    1,
                    "subject description must not be capitalized".to_owned(),
                ));
            }
            SubjectCase::Capitalized | SubjectCase::Lowercase => {}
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

fn normalize_commit_lines(raw: &str, comments: CommentHandling) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in raw.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if comments == CommentHandling::Strip {
            if line.starts_with("# ------------------------ >8 ------------------------") {
                break;
            }
            if line.starts_with('#') {
                continue;
            }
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
