//! Checks task links in root ignores, nested ignores, and inline mutes.

use std::path::Path;

use globset::{Glob, GlobSet, GlobSetBuilder};
use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation, Span, sort_diagnostics},
    error::KibanError,
    plan::{AuditLevel, DisableConfig, ResolvedTaskRow, Severity, TaskQueueConfig},
};
use kiban_syntax::{
    Parser,
    ignore::{FileSuppressions, collect_suppressions_with_config},
    lang::Language,
};
use regex::Regex;

use super::index::{TaskIndex, TaskManifestCache, TaskRecord, TaskState};

/// Rule ID emitted when a suppression cites a task ID absent from all task
/// sources.
pub const UNKNOWN_TASK_RULE: &str = "kiban/unknown-task";

/// Rule ID emitted when a suppression cites a closed task.
pub const CLOSED_TASK_RULE: &str = "kiban/closed-task";

/// Rule ID emitted when a protected rule or ignore entry lacks a required task
/// link.
pub const MISSING_TASK_LINK_RULE: &str = "kiban/missing-task-link";

/// Rule ID emitted when an open task lacks expected removal criteria.
pub const MISSING_REMOVAL_CRITERIA_RULE: &str = "kiban/missing-removal-criteria";

/// Rule ID emitted when a configured task manifest file does not exist.
pub const MISSING_TASK_SOURCE_RULE: &str = "kiban/missing-task-source";

/// Rule ID emitted when a configured task manifest fails to parse or decode.
pub const INVALID_TASK_MANIFEST_RULE: &str = "kiban/invalid-task-manifest";

/// Where a suppression site was declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressionOrigin {
    /// Entry in root `.kiban/init.luau` `ignore { ... }`.
    RootIgnore,
    /// Rule in a nested `.kibanignore` file.
    NestedIgnore,
    /// Inline `kiban-disable` / `kiban-disable-next-line` / `kiban-ignore`
    /// comment.
    InlineDisable,
}

/// One suppression site audited against [`TaskIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuppressionSite {
    /// Whether the suppression came from root ignore, nested ignore, or inline
    /// comment.
    pub origin: SuppressionOrigin,
    /// Repository-relative POSIX path for diagnostics.
    pub path: String,
    /// Exact 1-indexed span of the suppression declaration.
    pub span: Span,
    /// Rule IDs (inline disable) or path patterns (ignore entry).
    pub targets: Vec<String>,
    /// Cited task ID, if present.
    pub task: Option<String>,
}

/// Controls unknown-task checks when a Phase-2 hook is blocked in LSP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolverTrustMode {
    /// All configured local files and Phase-2 hooks ran.
    Complete,
    /// A Phase-2 hook did not run because the repo is untrusted in LSP.
    /// Local files still flag closed tasks, while unknown-task alerts stay off.
    ResolverBlocked,
}

/// Fast byte check for inline mute tags before running Tree-sitter.
#[must_use]
pub fn source_may_contain_suppression(source: &[u8], prefix: &str) -> bool {
    let effective = if prefix.is_empty() { "kiban-disable" } else { prefix };
    contains_bytes(source, effective.as_bytes()) || contains_bytes(source, b"kiban-ignore")
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Converts parsed inline [`FileSuppressions`] into auditable
/// [`SuppressionSite`] entries.
#[must_use]
pub fn collect_inline_suppression_sites(
    path: &str,
    suppressions: &FileSuppressions,
) -> Vec<SuppressionSite> {
    suppressions
        .entries
        .iter()
        .map(|entry| {
            SuppressionSite::inline(
                path.to_owned(),
                entry.span,
                entry.rule_ids.clone(),
                entry.task.clone(),
            )
        })
        .collect()
}

impl SuppressionSite {
    const fn inline(path: String, span: Span, targets: Vec<String>, task: Option<String>) -> Self {
        Self {
            origin: SuppressionOrigin::InlineDisable,
            path,
            span,
            targets,
            task,
        }
    }
}

/// Extracts inline [`SuppressionSite`] entries from a single source buffer
/// without running lint rules.
#[must_use]
pub fn collect_buffer_inline_sites(
    rel_path: &str,
    source: &str,
    disable_cfg: &DisableConfig,
) -> Vec<SuppressionSite> {
    let bytes = source.as_bytes();
    source_may_contain_suppression(bytes, &disable_cfg.prefix)
        .then(|| {
            Language::from_path(Path::new(rel_path))
                .or_else(|| Language::from_shebang(bytes))
                .and_then(Language::try_grammar)
        })
        .flatten()
        .and_then(|grammar| {
            let mut parser = Parser::new();
            parser.set_language(&grammar).ok()?;
            parser.parse(bytes, None)
        })
        .map_or_else(Vec::new, |tree| {
            let suppressions =
                collect_suppressions_with_config(rel_path, &tree, bytes, disable_cfg);
            collect_inline_suppression_sites(rel_path, &suppressions)
        })
}

/// Loads local task files and Phase-2 rows, then checks all `sites`.
///
/// # Errors
///
/// Fails with [`KibanError`] if a rule glob or regex pattern is bad.
pub fn run_task_queue_audit(
    repo_root: &Path,
    config: &TaskQueueConfig,
    extra_rows: &[ResolvedTaskRow],
    sites: &[SuppressionSite],
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut cache = TaskManifestCache::new();
    let mut loaded = cache.load_index(repo_root, config, extra_rows);
    let audit_diags =
        audit_suppression_sites(config, &loaded.index, sites, ResolverTrustMode::Complete)?;
    loaded.diagnostics.extend(audit_diags);
    sort_diagnostics(&mut loaded.diagnostics);
    Ok(loaded.diagnostics)
}

/// Checks `sites` against `index` and returns sorted findings.
///
/// # Errors
///
/// Fails with [`KibanError::InvalidPattern`] on a bad glob or regex.
pub fn audit_suppression_sites(
    config: &TaskQueueConfig,
    index: &TaskIndex,
    sites: &[SuppressionSite],
    trust_mode: ResolverTrustMode,
) -> Result<Vec<Diagnostic>, KibanError> {
    let required_rules = compile_rule_globs(&config.require_task_for_rules)?;
    let criteria_regex = config
        .removal_criteria_pattern
        .as_deref()
        .map(|pat| {
            Regex::new(pat)
                .map_err(|err| KibanError::invalid_pattern("removal_criteria_pattern", pat, err))
        })
        .transpose()?;

    let mut diagnostics = Vec::new();
    for site in sites {
        let task_id = site
            .task
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(task_id) = task_id else {
            check_missing_task_link(site, config, &required_rules, &mut diagnostics);
            continue;
        };

        let Some(record) = index.get(task_id) else {
            if trust_mode == ResolverTrustMode::Complete
                && let Some(severity) = audit_to_severity(config.on_unknown_task)
            {
                diagnostics.push(unknown_task_diag(site, task_id, severity));
            }
            continue;
        };

        match record.state {
            TaskState::Closed => {
                if let Some(severity) = audit_to_severity(config.on_closed_task) {
                    diagnostics.push(closed_task_diag(site, record, severity));
                }
            }
            TaskState::Open => {
                if let Some(severity) = audit_to_severity(config.on_missing_removal_criteria)
                    && !matches_removal_criteria(site, record, criteria_regex.as_ref())
                {
                    diagnostics.push(missing_criteria_diag(site, record, severity));
                }
            }
        }
    }

    sort_diagnostics(&mut diagnostics);
    Ok(diagnostics)
}

fn compile_rule_globs(patterns: &[String]) -> Result<GlobSet, KibanError> {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let glob = Glob::new(pat)
            .map_err(|err| KibanError::invalid_pattern("require_task_for_rules glob", pat, err))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|err| KibanError::invalid_pattern("require_task_for_rules", "globset", err))
}

fn check_missing_task_link(
    site: &SuppressionSite,
    config: &TaskQueueConfig,
    required_rules: &GlobSet,
    out: &mut Vec<Diagnostic>,
) {
    match site.origin {
        SuppressionOrigin::RootIgnore if config.require_task_on_ignore => {
            out.push(Diagnostic {
                rule_id: MISSING_TASK_LINK_RULE.to_owned(),
                path: site.path.clone(),
                span: site.span,
                severity: Severity::Error,
                message: format!("ignore entry {:?} requires an open task link", site.targets),
                note: Some(
                    r#"Add `task = "<ID>"` referencing an open item in the task queue."#.to_owned(),
                ),
                fix: None,
                related: Vec::new(),
            });
        }
        SuppressionOrigin::NestedIgnore if config.require_task_on_ignore => {
            out.push(Diagnostic {
                rule_id: MISSING_TASK_LINK_RULE.to_owned(),
                path: site.path.clone(),
                span: site.span,
                severity: Severity::Error,
                message: format!(
                    "nested ignore pattern {:?} requires an open task link",
                    site.targets
                ),
                note: Some(
                    "Add `# task: <ID>` above this ignore rule referencing an open item in the task queue."
                        .to_owned(),
                ),
                fix: None,
                related: Vec::new(),
            });
        }
        SuppressionOrigin::InlineDisable => {
            for rule_id in &site.targets {
                if required_rules.is_match(rule_id) {
                    out.push(Diagnostic {
                        rule_id: MISSING_TASK_LINK_RULE.to_owned(),
                        path: site.path.clone(),
                        span: site.span,
                        severity: Severity::Error,
                        message: format!(
                            "inline suppression for {rule_id:?} requires an open task link"
                        ),
                        note: Some(
                            "Add `task:<ID>` or `task=<ID>` referencing an open item in the task queue."
                                .to_owned(),
                        ),
                        fix: None,
                        related: Vec::new(),
                    });
                }
            }
        }
        SuppressionOrigin::RootIgnore | SuppressionOrigin::NestedIgnore => {}
    }
}

fn unknown_task_diag(site: &SuppressionSite, task_id: &str, severity: Severity) -> Diagnostic {
    Diagnostic {
        rule_id: UNKNOWN_TASK_RULE.to_owned(),
        path: site.path.clone(),
        span: site.span,
        severity,
        message: format!("suppression cites unknown task {task_id:?}"),
        note: Some("Reference an existing open task ID from the configured task queue.".to_owned()),
        fix: None,
        related: Vec::new(),
    }
}

fn closed_task_diag(site: &SuppressionSite, record: &TaskRecord, severity: Severity) -> Diagnostic {
    let row = &record.row;
    let related = row.line.map_or_default(|line| {
        vec![RelatedLocation {
            path: row.source_path.clone(),
            span: Span {
                line,
                column: 1,
                end_line: line,
                end_column: 1,
                byte_start: 0,
                byte_end: 0,
            },
            message: format!("task {:?} has status {:?}", row.id, row.status),
        }]
    });

    Diagnostic {
        rule_id: CLOSED_TASK_RULE.to_owned(),
        path: site.path.clone(),
        span: site.span,
        severity,
        message: format!(
            "task {:?} is closed (status {:?}); remove this suppression",
            row.id, row.status
        ),
        note: Some(format!(
            "Task {:?} in {} is closed; drop the expired skip.",
            row.id, row.source_path
        )),
        fix: None,
        related,
    }
}

fn missing_criteria_diag(
    site: &SuppressionSite,
    record: &TaskRecord,
    severity: Severity,
) -> Diagnostic {
    let row = &record.row;
    Diagnostic {
        rule_id: MISSING_REMOVAL_CRITERIA_RULE.to_owned(),
        path: site.path.clone(),
        span: site.span,
        severity,
        message: format!(
            "open task {:?} lacks removal criteria for this suppression",
            row.id
        ),
        note: Some(format!(
            "Mention the suppressed rule ID, file path, or configured `removal_criteria_pattern` in task {:?} ({}).",
            row.id, row.source_path
        )),
        fix: None,
        related: Vec::new(),
    }
}

fn matches_removal_criteria(
    site: &SuppressionSite,
    record: &TaskRecord,
    custom_pattern: Option<&Regex>,
) -> bool {
    if let Some(regex) = custom_pattern {
        return regex.is_match(&record.row.criteria_text);
    }
    let text = record.row.criteria_text.as_str();
    if text.trim().is_empty() {
        return false;
    }
    site.targets
        .iter()
        .any(|target| !target.is_empty() && text.contains(target.as_str()))
        || (site.origin != SuppressionOrigin::RootIgnore && text.contains(&site.path))
}

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}
