//! Ordered `ignore` list check with `!` negation and audit gates.

#[cfg(test)]
mod tests;

use globset::GlobMatcher;
use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{AuditLevel, IgnoreConfig, Severity};

/// Rule ID when an `ignore` entry matches zero files.
pub const UNUSED_IGNORE_RULE: &str = "kiban/unused-ignore";

/// Rule ID when an `ignore` entry has no `reason`.
pub const MISSING_IGNORE_REASON_RULE: &str = "kiban/missing-ignore-reason";

struct CompiledPattern {
    negated: bool,
    matcher: GlobMatcher,
}

struct CompiledEntry {
    raw_paths: Vec<String>,
    patterns: Vec<CompiledPattern>,
    reason: Option<String>,
    on_unused: Option<AuditLevel>,
    matched_count: usize,
}

/// Runs `config` over `paths` and returns skip flags plus audit findings.
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when an ignore glob is invalid.
pub fn filter_ignored_paths(
    paths: &[String],
    config: &IgnoreConfig,
) -> Result<(Vec<bool>, Vec<Diagnostic>), KibanError> {
    if config.entries.is_empty() {
        return Ok((vec![false; paths.len()], Vec::new()));
    }

    let mut compiled = Vec::with_capacity(config.entries.len());
    for entry in &config.entries {
        let mut patterns = Vec::with_capacity(entry.paths.len());
        for raw in &entry.paths {
            let (negated, body) = raw
                .strip_prefix('!')
                .map_or((false, raw.as_str()), |rest| (true, rest));
            let matcher = globset::Glob::new(body)
                .map_err(|err| KibanError::Plan(format!("invalid ignore glob {raw:?}: {err}")))?
                .compile_matcher();
            patterns.push(CompiledPattern { negated, matcher });
        }
        compiled.push(CompiledEntry {
            raw_paths: entry.paths.clone(),
            patterns,
            reason: entry.reason.clone(),
            on_unused: entry.on_unused,
            matched_count: 0,
        });
    }

    let mut ignored_flags = vec![false; paths.len()];
    for (path_idx, rel_path) in paths.iter().enumerate() {
        let mut is_ignored = false;
        for entry in &mut compiled {
            for pat in &entry.patterns {
                if pat.matcher.is_match(rel_path) {
                    is_ignored = !pat.negated;
                    entry.matched_count += 1;
                }
            }
        }
        if let Some(slot) = ignored_flags.get_mut(path_idx) {
            *slot = is_ignored;
        }
    }

    let mut diagnostics = Vec::new();
    for entry in &compiled {
        let effective_unused = entry.on_unused.unwrap_or(config.on_unused_ignore);
        if entry.matched_count == 0
            && let Some(severity) = audit_to_severity(effective_unused)
        {
            diagnostics.push(config_diag(
                UNUSED_IGNORE_RULE,
                severity,
                format!("unused ignore entry {:?}", entry.raw_paths),
                r#"Remove dead ignore globs or set `on_unused = "ignore"` for shared template globs."#,
            ));
        }

        let missing_reason = entry
            .reason
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
        if missing_reason && let Some(severity) = audit_to_severity(config.on_missing_reason) {
            diagnostics.push(config_diag(
                MISSING_IGNORE_REASON_RULE,
                severity,
                format!("ignore entry {:?} is missing `reason`", entry.raw_paths),
                r#"Add `reason = "..."` explaining why these paths are ignored."#,
            ));
        }
    }

    Ok((ignored_flags, diagnostics))
}

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}

fn config_diag(rule_id: &str, severity: Severity, message: String, note: &str) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        path: ".kiban/init.luau".to_owned(),
        span: Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        },
        severity,
        message,
        note: Some(note.to_owned()),
        fix: None,
        related: Vec::new(),
    }
}
