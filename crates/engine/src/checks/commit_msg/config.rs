//! Configuration types and deserialization for `git/commit-msg`.

use std::collections::BTreeSet;

use kiban_core::error::KibanError;
use kiban_core::plan::Plan;
use serde::{Deserialize, Deserializer};

use super::super::parse_rule_config;
use super::COMMIT_MSG_RULE;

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
