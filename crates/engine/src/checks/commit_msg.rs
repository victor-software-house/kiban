//! Commit message checks (`git/commit-msg`).

mod config;
#[cfg(test)]
mod tests;
mod verbs;

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::Severity,
};

pub use self::config::{CommentHandling, CommitMsgConfig, CommitStyle, RuleSwitch, SubjectCase};
use self::verbs::NON_IMPERATIVE_LEADS;

/// Rule ID emitted by native commit message validation.
pub const COMMIT_MSG_RULE: &str = "git/commit-msg";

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

    let subject = match lines.first().map(String::as_str) {
        None => {
            out.push(commit_diag(
                label,
                1,
                "commit message must not be empty".to_owned(),
            ));
            return out;
        }
        Some(subject) if subject.trim().is_empty() => {
            out.push(commit_diag(
                label,
                1,
                "commit subject must not be empty".to_owned(),
            ));
            return out;
        }
        Some(subject) if cfg.merge_commit == RuleSwitch::Enabled && is_merge_subject(subject) => {
            return out;
        }
        Some(subject) if cfg.no_fixup == RuleSwitch::Enabled && is_fixup_subject(subject) => {
            out.push(commit_diag(
                label,
                1,
                "fixup, squash, and amend commits are not allowed".to_owned(),
            ));
            return out;
        }
        Some(subject) => subject,
    };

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
    let (prefix, desc) = match subject.split_once(':') {
        None => {
            out.push(commit_diag(
                label,
                1,
                "subject must follow Conventional Commits: <type>[(scope)]: <description>"
                    .to_owned(),
            ));
            return None;
        }
        Some((prefix, raw_desc)) => match raw_desc.strip_prefix(' ') {
            None => {
                out.push(commit_diag(
                    label,
                    1,
                    "subject must have a single space after ':'".to_owned(),
                ));
                return None;
            }
            Some(desc) if desc.is_empty() || desc.starts_with(' ') => {
                out.push(commit_diag(
                    label,
                    1,
                    "subject description must not be empty or start with extra spaces".to_owned(),
                ));
                return None;
            }
            Some(desc) => (prefix, desc),
        },
    };

    let header = prefix.strip_suffix('!').unwrap_or(prefix);
    let (commit_type, scope) = if let Some((kind, rest)) = header.split_once('(') {
        let Some(scope_str) = rest.strip_suffix(')') else {
            out.push(commit_diag(
                label,
                1,
                "commit scope must close with ')'".to_owned(),
            ));
            return None;
        };
        (kind, Some(scope_str))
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
    if lines.get(1).is_some_and(|line| !line.trim().is_empty()) {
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
    if has_http_url(trimmed) {
        return true;
    }
    trimmed.split_once(": ").is_some_and(|(key, _)| {
        !key.is_empty()
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && key.contains('-')
    })
}

fn has_http_url(text: &str) -> bool {
    let mut rest = text;
    while let Some((prefix, after)) = rest.split_once("://") {
        if prefix.ends_with("http") || prefix.ends_with("https") {
            return true;
        }
        rest = after;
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
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}
