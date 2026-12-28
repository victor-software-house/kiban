//! Audit findings and glob helpers for `IgnoreStack`.

use std::sync::atomic::{AtomicUsize, Ordering};

use blake3::Hasher;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use kiban_core::{
    diagnostic::{Diagnostic, Span, sort_diagnostics},
    error::KibanError,
    plan::{AuditLevel, IgnoreConfig, IgnoreEntry, Severity},
};
use kiban_index::{
    IgnoreFrameCache, ROOT_PARENT_HASH, compute_chain_hash, is_same_or_descendant,
    normalize_folder_path,
};

use super::{
    parser::{
        MISSING_IGNORE_REASON_RULE, NestedIgnoreRule, ParsedNestedIgnoreFile, UNUSED_IGNORE_RULE,
    },
    stack::{CompiledRootPattern, IgnoreAuditScope},
};

pub(super) struct CompiledNestedRule {
    pub(super) rule: NestedIgnoreRule,
    pub(super) file_matcher: GlobSet,
    pub(super) dir_matcher: GlobSet,
    pub(super) hits: AtomicUsize,
}

pub(super) struct CompiledNestedFrame {
    pub(super) file_path: String,
    pub(super) rules: Vec<CompiledNestedRule>,
    pub(super) parse_diagnostics: Vec<Diagnostic>,
    pub(super) has_negation: bool,
}

pub(super) fn compile_nested_frame(
    parsed: ParsedNestedIgnoreFile,
) -> Result<CompiledNestedFrame, KibanError> {
    let mut compiled_rules = Vec::with_capacity(parsed.rules.len());
    let mut has_negation = false;
    for rule in parsed.rules {
        if rule.negated {
            has_negation = true;
        }
        let (file_matcher, dir_matcher) = compile_nested_rule_matchers(&rule)?;
        compiled_rules.push(CompiledNestedRule {
            rule,
            file_matcher,
            dir_matcher,
            hits: AtomicUsize::new(0),
        });
    }
    Ok(CompiledNestedFrame {
        file_path: parsed.file_path,
        rules: compiled_rules,
        parse_diagnostics: parsed.diagnostics,
        has_negation,
    })
}

fn compile_nested_rule_matchers(rule: &NestedIgnoreRule) -> Result<(GlobSet, GlobSet), KibanError> {
    let pat = rule.pattern.as_str();
    let mut file_patterns = Vec::new();
    let mut dir_patterns = Vec::new();

    if rule.anchored {
        if rule.dir_only {
            file_patterns.push(format!("{pat}/**"));
        } else if pat.ends_with("/**") {
            file_patterns.push(pat.to_owned());
        } else {
            file_patterns.push(pat.to_owned());
            file_patterns.push(format!("{pat}/**"));
        }
        let dir_base = pat.strip_suffix("/**").unwrap_or(pat);
        dir_patterns.push(dir_base.to_owned());
        dir_patterns.push(format!("{dir_base}/**"));
    } else {
        if rule.dir_only {
            file_patterns.push(format!("{pat}/**"));
            file_patterns.push(format!("**/{pat}/**"));
        } else if pat.ends_with("/**") {
            file_patterns.push(pat.to_owned());
            file_patterns.push(format!("**/{pat}"));
        } else {
            file_patterns.push(pat.to_owned());
            file_patterns.push(format!("**/{pat}"));
            file_patterns.push(format!("{pat}/**"));
            file_patterns.push(format!("**/{pat}/**"));
        }
        let dir_base = pat.strip_suffix("/**").unwrap_or(pat);
        dir_patterns.push(dir_base.to_owned());
        dir_patterns.push(format!("**/{dir_base}"));
        dir_patterns.push(format!("{dir_base}/**"));
        dir_patterns.push(format!("**/{dir_base}/**"));
    }

    let file_set = build_literal_glob_set(&file_patterns, &rule.raw_pattern)?;
    let dir_set = build_literal_glob_set(&dir_patterns, &rule.raw_pattern)?;
    Ok((file_set, dir_set))
}

fn build_literal_glob_set(patterns: &[String], raw_pattern: &str) -> Result<GlobSet, KibanError> {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let glob = GlobBuilder::new(pat)
            .literal_separator(true)
            .build()
            .map_err(|err| KibanError::invalid_pattern("nested ignore glob", raw_pattern, err))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|err| KibanError::invalid_pattern("nested ignore glob", raw_pattern, err))
}

pub(super) fn compute_root_hash(config: &IgnoreConfig, generated_globs: &[String]) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(config.nested_filename.as_bytes());
    hasher.update(b"\0");
    for key in &config.nested_metadata_keys {
        hasher.update(key.as_bytes());
        hasher.update(b",");
    }
    hasher.update(b"\0");
    for glob in generated_globs {
        hasher.update(glob.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"\0");
    for entry in &config.entries {
        for pat in &entry.paths {
            hasher.update(pat.as_bytes());
            hasher.update(b"\n");
        }
        hasher.update(b";");
    }
    let content_hash = *hasher.finalize().as_bytes();
    compute_chain_hash("__root__", &content_hash, &ROOT_PARENT_HASH)
}

pub(super) struct CompiledRootEntry {
    pub(super) entry: IgnoreEntry,
    pub(super) patterns: Vec<CompiledRootPattern>,
    pub(super) hits: AtomicUsize,
}

pub(super) fn collect_audit_diagnostics(
    config: &IgnoreConfig,
    root_entries: &[CompiledRootEntry],
    cache: &IgnoreFrameCache<Option<CompiledNestedFrame>>,
    scope: IgnoreAuditScope<'_>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let is_full = matches!(scope, IgnoreAuditScope::Full);

    for root_entry in root_entries {
        let entry = &root_entry.entry;
        let effective_unused = entry.on_unused.unwrap_or(config.on_unused_ignore);
        if is_full
            && root_entry.hits.load(Ordering::Relaxed) == 0
            && let Some(severity) = audit_to_severity(effective_unused)
        {
            diagnostics.push(root_config_diag(
                UNUSED_IGNORE_RULE,
                severity,
                format!("unused ignore entry {:?}", entry.paths),
                r#"Remove dead ignore globs or set `on_unused = "ignore"` for shared template globs."#,
            ));
        }
        let missing_reason = entry
            .reason
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
        if missing_reason && let Some(severity) = audit_to_severity(config.on_missing_reason) {
            diagnostics.push(root_config_diag(
                MISSING_IGNORE_REASON_RULE,
                severity,
                format!("ignore entry {:?} is missing `reason`", entry.paths),
                r#"Add `reason = "..."` explaining why these paths are ignored."#,
            ));
        }
    }

    if config.nested_enabled {
        for folder in cache.folder_paths() {
            let Some(Some(frame)) = cache.get_by_folder(folder).map(|c| &c.frame) else {
                continue;
            };
            if !folder_in_audit_scope(folder, &frame.file_path, scope) {
                continue;
            }
            diagnostics.extend(frame.parse_diagnostics.iter().cloned());
            collect_frame_missing_reason_diags(frame, config, &mut diagnostics);
            if is_full {
                collect_frame_unused_diags(frame, config, &mut diagnostics);
            }
        }
    }

    sort_diagnostics(&mut diagnostics);
    diagnostics
}

pub(super) fn collect_frame_missing_reason_diags(
    frame: &CompiledNestedFrame,
    config: &IgnoreConfig,
    out: &mut Vec<Diagnostic>,
) {
    let Some(severity) = audit_to_severity(config.effective_nested_on_missing_reason()) else {
        return;
    };
    for compiled_rule in &frame.rules {
        let missing = compiled_rule
            .rule
            .meta
            .reason
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
        if missing {
            out.push(Diagnostic {
                rule_id: MISSING_IGNORE_REASON_RULE.to_owned(),
                path: frame.file_path.clone(),
                span: compiled_rule.rule.span,
                severity,
                message: format!(
                    "ignore pattern {:?} is missing `# reason:`",
                    compiled_rule.rule.raw_pattern
                ),
                note: Some("Add `# reason: <why>` immediately above the rule block.".to_owned()),
                fix: None,
                related: Vec::new(),
            });
        }
    }
}

pub(super) fn collect_frame_unused_diags(
    frame: &CompiledNestedFrame,
    config: &IgnoreConfig,
    out: &mut Vec<Diagnostic>,
) {
    for compiled_rule in &frame.rules {
        if compiled_rule.hits.load(Ordering::Relaxed) > 0 {
            continue;
        }
        let level = compiled_rule
            .rule
            .meta
            .on_unused
            .unwrap_or_else(|| config.effective_nested_on_unused());
        if let Some(severity) = audit_to_severity(level) {
            out.push(Diagnostic {
                rule_id: UNUSED_IGNORE_RULE.to_owned(),
                path: frame.file_path.clone(),
                span: compiled_rule.rule.span,
                severity,
                message: format!("unused ignore pattern {:?}", compiled_rule.rule.raw_pattern),
                note: Some(
                    "Remove dead ignore patterns or add `# on-unused: ignore` above the rule block."
                        .to_owned(),
                ),
                fix: None,
                related: Vec::new(),
            });
        }
    }
}

pub(super) fn folder_in_audit_scope(
    folder: &str,
    file_path: &str,
    scope: IgnoreAuditScope<'_>,
) -> bool {
    match scope {
        IgnoreAuditScope::Full => true,
        IgnoreAuditScope::Scoped(active_paths) => active_paths.iter().any(|path| {
            let normalized = normalize_rel_path(path);
            normalized == file_path || {
                let doc_folder = folder_for_file(&normalized);
                is_same_or_descendant(&doc_folder, folder)
            }
        }),
    }
}

pub(super) fn normalize_rel_path(raw: &str) -> String {
    let posix = raw.replace('\\', "/");
    let mut trimmed = posix.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.trim_start_matches('/').to_owned()
}

/// Returns the normalized parent folder of `rel_path`.
#[must_use]
pub fn folder_for_file(rel_path: &str) -> String {
    let normalized = normalize_rel_path(rel_path);
    match normalized.rsplit_once('/') {
        Some((dir, _)) => normalize_folder_path(dir),
        None => String::new(),
    }
}

pub(super) const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}

pub(super) fn root_config_diag(
    rule_id: &str,
    severity: Severity,
    message: String,
    note: &str,
) -> Diagnostic {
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
