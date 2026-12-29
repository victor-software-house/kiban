//! Readers for `index.scip`, lookup tables, and compiler JSON logs.
//!
//! Expands globs, checks file hashes, and filters compiler logs with ignores,
//! mutes, and baselines.

pub mod compiler_json;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    slice,
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    plan::{ArtifactsConfig, AuditLevel, DisableConfig, IgnoreConfig, Severity},
};
use kiban_index::{
    ArtifactOverlay, FreshnessOptions, UnverifiedHashPolicy, ingest_lookup_table_into_overlay,
    ingest_scip_into_overlay,
};
use kiban_syntax::{
    Parser,
    ignore::{apply_suppressions_with_config, collect_suppressions_with_config},
    lang::Language,
};
use serde::Serialize;

pub use self::compiler_json::{parse_compiler_json_str, read_compiler_json_file};
use crate::{ignore_eval::filter_ignored_paths, structure::load_diagnostic_baselines};

/// Rule ID when an offline artifact is stale against disk.
pub const STALE_ARTIFACT_RULE: &str = "kiban/stale-artifact";
/// Rule ID when a set artifact path or glob matches no file.
pub const MISSING_ARTIFACT_RULE: &str = "kiban/missing-artifact";
/// Rule ID under `--require-evidence` when set artifacts are stale or missing.
pub const ARTIFACT_EVIDENCE_RULE: &str = "kiban/artifact-evidence";

/// Sets if stale or missing artifacts emit a hard gap error.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EvidenceRequirement {
    /// Use `artifacts.on_stale` and `artifacts.on_missing` only.
    #[default]
    FromPolicy,
    /// Fail with [`ARTIFACT_EVIDENCE_RULE`] when any set artifact is stale or
    /// missing.
    RequireEvidence,
}

/// Counts kept when offline artifacts load during a run.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactIngestionSummary {
    /// Count of loaded `index.scip` files.
    pub scip_files: usize,
    /// Count of loaded lookup table files.
    pub lookup_table_files: usize,
    /// Count of loaded compiler JSON files.
    pub compiler_json_files: usize,
    /// Fresh docs merged into the overlay.
    pub fresh_documents: usize,
    /// Stale docs kept at base score.
    pub stale_documents: usize,
    /// Set paths or globs that matched no file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_artifacts: Vec<String>,
    /// Artifact files that had stale docs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_artifacts: Vec<String>,
    /// Compiler hits left after ignore, mute, and baseline checks.
    pub compiler_diagnostics_loaded: usize,
}

/// Matched files and unmatched globs from disk lookup.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExpandedArtifacts {
    /// Unique `(abs_path, display_path)` pairs found on disk.
    pub matched: Vec<(PathBuf, String)>,
    /// Paths or globs that matched no file.
    pub missing: Vec<String>,
}

/// Result of reading set offline artifacts.
#[derive(Debug, Default, Clone)]
pub struct ArtifactLoadOutcome {
    /// Fresh symbol, ref, and subtype overlay for `WorkspaceIndex` and
    /// `kiban-arch`.
    pub overlay: ArtifactOverlay,
    /// Stale notices, missing notices, gap errors, and compiler hits.
    pub diagnostics: Vec<Diagnostic>,
    /// Counts and stale or missing paths for JSON output.
    pub summary: ArtifactIngestionSummary,
}

/// Reads `index.scip` and lookup tables into an [`ArtifactOverlay`].
///
/// # Errors
///
/// Fails with [`KibanError`] on bad globs, size caps, or corrupt files.
pub fn load_index_artifacts(
    repo_root: &Path,
    config: &ArtifactsConfig,
    requirement: EvidenceRequirement,
) -> Result<ArtifactLoadOutcome, KibanError> {
    config.validate()?;
    let mut outcome = ArtifactLoadOutcome::default();
    if config.scip.is_empty() && config.lookup_tables.is_empty() {
        return Ok(outcome);
    }

    let freshness_opts = FreshnessOptions {
        max_artifact_bytes: config.max_artifact_bytes,
        unverified_hash_policy: if config.trust_unverified_hashes {
            UnverifiedHashPolicy::trust_unverified()
        } else {
            UnverifiedHashPolicy::require_verified()
        },
    };

    let scip_expanded = expand_artifact_patterns(repo_root, &config.scip)?;
    for (abs_path, display) in &scip_expanded.matched {
        ingest_scip_into_overlay(
            repo_root,
            abs_path,
            display,
            freshness_opts,
            &mut outcome.overlay,
        )?;
        outcome.summary.scip_files += 1;
    }

    let lookup_expanded = expand_artifact_patterns(repo_root, &config.lookup_tables)?;
    for (abs_path, display) in &lookup_expanded.matched {
        ingest_lookup_table_into_overlay(
            repo_root,
            abs_path,
            display,
            freshness_opts,
            &mut outcome.overlay,
        )?;
        outcome.summary.lookup_table_files += 1;
    }

    outcome.summary.missing_artifacts.extend(
        scip_expanded
            .missing
            .into_iter()
            .chain(lookup_expanded.missing),
    );
    finalize_overlay_notices(config, requirement, &mut outcome);
    Ok(outcome)
}

/// Reads `index.scip`, lookup tables, and compiler JSON logs.
///
/// Applies ignores, inline mutes, and `.kiban/baseline.toml` caps to compiler
/// hits.
///
/// # Errors
///
/// Fails with [`KibanError`] on bad globs, size caps, or corrupt files.
pub fn load_all_artifacts(
    repo_root: &Path,
    config: &ArtifactsConfig,
    ignore_cfg: &IgnoreConfig,
    disable_cfg: &DisableConfig,
    requirement: EvidenceRequirement,
) -> Result<ArtifactLoadOutcome, KibanError> {
    config.validate()?;
    let mut outcome = load_index_artifacts(repo_root, config, EvidenceRequirement::FromPolicy)?;
    if config.compiler_json.is_empty() {
        if requirement == EvidenceRequirement::RequireEvidence {
            append_evidence_errors(&mut outcome);
        }
        return Ok(outcome);
    }

    let mut raw_compiler_diags = Vec::new();
    let mut missing_compiler = Vec::new();
    for spec in &config.compiler_json {
        let expanded = expand_artifact_patterns(repo_root, slice::from_ref(&spec.path))?;
        missing_compiler.extend(expanded.missing);
        for (abs_path, _) in expanded.matched {
            let loaded =
                read_compiler_json_file(repo_root, &abs_path, spec, config.max_artifact_bytes)?;
            raw_compiler_diags.extend(loaded);
            outcome.summary.compiler_json_files += 1;
        }
    }

    for missing in &missing_compiler {
        emit_missing_notice(missing, config.on_missing, &mut outcome.diagnostics);
    }
    outcome.summary.missing_artifacts.extend(missing_compiler);

    let after_ignore = filter_compiler_diags_by_ignore(raw_compiler_diags, ignore_cfg)?;
    let after_disable =
        filter_compiler_diags_by_inline_disable(repo_root, after_ignore, disable_cfg);
    let baseline_caps = load_diagnostic_baselines(repo_root);
    let filtered = apply_diagnostic_baseline_caps(after_disable, &baseline_caps);
    outcome.summary.compiler_diagnostics_loaded = filtered.len();
    outcome.diagnostics.extend(filtered);

    if requirement == EvidenceRequirement::RequireEvidence {
        append_evidence_errors(&mut outcome);
    }
    Ok(outcome)
}

fn finalize_overlay_notices(
    config: &ArtifactsConfig,
    requirement: EvidenceRequirement,
    outcome: &mut ArtifactLoadOutcome,
) {
    outcome.summary.fresh_documents = outcome.overlay.fresh_documents;
    outcome.summary.stale_documents = outcome.overlay.stale_notices.len();

    let mut stale_set = BTreeSet::new();
    for notice in &outcome.overlay.stale_notices {
        stale_set.insert(notice.artifact_path.clone());
        if let Some(sev) = audit_to_severity(config.on_stale) {
            outcome.diagnostics.push(Diagnostic {
                rule_id: STALE_ARTIFACT_RULE.to_owned(),
                path: notice.document_path.clone(),
                span: first_line_span(),
                severity: sev,
                message: format!(
                    "stale artifact `{}` for `{}`: {}",
                    notice.artifact_path, notice.document_path, notice.reason
                ),
                note: Some("Regenerate the artifact or adjust `artifacts.on_stale`.".to_owned()),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
    }
    outcome.summary.stale_artifacts = stale_set.into_iter().collect();

    for missing in &outcome.summary.missing_artifacts {
        emit_missing_notice(missing, config.on_missing, &mut outcome.diagnostics);
    }

    if requirement == EvidenceRequirement::RequireEvidence {
        append_evidence_errors(outcome);
    }
}

fn emit_missing_notice(missing: &str, level: AuditLevel, out: &mut Vec<Diagnostic>) {
    if let Some(sev) = audit_to_severity(level) {
        out.push(Diagnostic {
            rule_id: MISSING_ARTIFACT_RULE.to_owned(),
            path: missing.to_owned(),
            span: first_line_span(),
            severity: sev,
            message: format!("configured artifact `{missing}` was not found"),
            note: Some(
                "Produce the artifact before running `kiban` or adjust `artifacts.on_missing`."
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

fn append_evidence_errors(outcome: &mut ArtifactLoadOutcome) {
    for missing in &outcome.summary.missing_artifacts {
        outcome.diagnostics.push(Diagnostic { rule_id: ARTIFACT_EVIDENCE_RULE.to_owned(),
        path: missing.clone(),
        span: first_line_span(),
        severity: Severity::Error,
        message: format!(
            "evidence coverage gap: configured artifact `{missing}` is missing under --require-evidence"
        ),
        note: Some("Generate all configured offline artifacts before running strict CI.".to_owned()),
        fix: None,
        related: Vec::new(), rich_message: None, rich_note: None });
    }
    for stale in &outcome.summary.stale_artifacts {
        outcome.diagnostics.push(Diagnostic { rule_id: ARTIFACT_EVIDENCE_RULE.to_owned(),
        path: stale.clone(),
        span: first_line_span(),
        severity: Severity::Error,
        message: format!(
            "evidence coverage gap: configured artifact `{stale}` is stale against disk under --require-evidence"
        ),
        note: Some("Rebuild the artifact against current source files.".to_owned()),
        fix: None,
        related: Vec::new(), rich_message: None, rich_note: None });
    }
}

fn filter_compiler_diags_by_ignore(
    diagnostics: Vec<Diagnostic>,
    ignore_cfg: &IgnoreConfig,
) -> Result<Vec<Diagnostic>, KibanError> {
    if ignore_cfg.entries.is_empty() || diagnostics.is_empty() {
        return Ok(diagnostics);
    }
    let mut quiet_cfg = ignore_cfg.clone();
    quiet_cfg.on_unused_ignore = AuditLevel::Ignore;
    quiet_cfg.on_missing_reason = AuditLevel::Ignore;
    quiet_cfg.nested_on_unused = Some(AuditLevel::Ignore);
    quiet_cfg.nested_on_missing_reason = Some(AuditLevel::Ignore);
    let paths: Vec<String> = diagnostics.iter().map(|d| d.path.clone()).collect();
    let (ignored_flags, _) = filter_ignored_paths(&paths, &quiet_cfg)?;
    Ok(diagnostics
        .into_iter()
        .zip(ignored_flags)
        .filter_map(|(diag, ignored)| (!ignored).then_some(diag))
        .collect())
}

fn filter_compiler_diags_by_inline_disable(
    repo_root: &Path,
    diagnostics: Vec<Diagnostic>,
    disable_cfg: &DisableConfig,
) -> Vec<Diagnostic> {
    if diagnostics.is_empty() {
        return diagnostics;
    }
    let mut by_file: BTreeMap<String, Vec<Diagnostic>> = BTreeMap::new();
    for diag in diagnostics {
        by_file.entry(diag.path.clone()).or_default().push(diag);
    }

    let quiet_disable = DisableConfig {
        prefix: disable_cfg.prefix.clone(),
        on_unused_disable: AuditLevel::Ignore,
        on_missing_reason: AuditLevel::Ignore,
    };
    let mut parser = Parser::new();
    let mut out = Vec::new();

    for (rel_path, file_diags) in by_file {
        let abs_path = repo_root.join(&rel_path);
        let Some((tree, source)) = Language::from_path(Path::new(&rel_path))
            .and_then(Language::try_grammar)
            .filter(|grammar| parser.set_language(grammar).is_ok())
            .and_then(|_| fs::read(&abs_path).ok())
            .and_then(|bytes| parser.parse(&bytes, None).map(|tree| (tree, bytes)))
        else {
            out.extend(file_diags);
            continue;
        };
        let suppressions =
            collect_suppressions_with_config(&rel_path, &tree, &source, &quiet_disable);
        out.extend(apply_suppressions_with_config(
            &rel_path,
            &suppressions,
            file_diags,
            &quiet_disable,
        ));
    }
    out
}

fn apply_diagnostic_baseline_caps(
    diagnostics: Vec<Diagnostic>,
    baseline_caps: &BTreeMap<String, usize>,
) -> Vec<Diagnostic> {
    if baseline_caps.is_empty() {
        return diagnostics;
    }
    let mut remaining = baseline_caps.clone();
    let mut kept = Vec::with_capacity(diagnostics.len());
    for diag in diagnostics {
        let key = format!("{}::{}", diag.path, diag.rule_id);
        let suppressed = remaining.get_mut(&key).is_some_and(|cap| {
            if *cap > 0 {
                *cap -= 1;
                true
            } else {
                false
            }
        });
        if !suppressed {
            kept.push(diag);
        }
    }
    kept
}

const DEFAULT_SKIPPED_WALK_DIRS: &[&str] = &[".git", "target", "node_modules", ".pm"];

/// Expands paths and globs under `repo_root`.
///
/// Each glob starts at its fixed dir prefix so `target/scip/*.scip` scans only
/// `target/scip`. Repo-wide globs skip `.git`, `target`, `node_modules`, and
/// `.pm` unless a pattern in that walk group names that dir. Globs that share
/// a root run in one `GlobSet` walk.
///
/// # Errors
///
/// Returns [`KibanError::InvalidPattern`] when a glob fails to compile.
pub fn expand_artifact_patterns(
    repo_root: &Path,
    patterns: &[String],
) -> Result<ExpandedArtifacts, KibanError> {
    let mut per_pattern_hits: Vec<Vec<(PathBuf, String)>> = vec![Vec::new(); patterns.len()];
    let mut glob_groups: BTreeMap<PathBuf, Vec<(usize, Glob)>> = BTreeMap::new();

    for (idx, raw) in patterns.iter().enumerate() {
        if has_glob_meta(raw) {
            let glob = Glob::new(raw)
                .map_err(|err| KibanError::invalid_pattern("artifact glob", raw, err))?;
            let prefix = literal_glob_prefix(raw);
            let walk_root = if prefix.as_os_str().is_empty() {
                repo_root.to_path_buf()
            } else {
                repo_root.join(prefix)
            };
            glob_groups.entry(walk_root).or_default().push((idx, glob));
        } else {
            let candidate = Path::new(raw);
            let abs = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                repo_root.join(candidate)
            };
            if abs.is_file()
                && let Some(slot) = per_pattern_hits.get_mut(idx)
            {
                slot.push((abs, raw.replace('\\', "/")));
            }
        }
    }

    for (walk_root, group) in glob_groups {
        if !walk_root.is_dir() {
            continue;
        }
        let mut builder = GlobSetBuilder::new();
        for (_, glob) in &group {
            builder.add(glob.clone());
        }
        let glob_set = builder
            .build()
            .map_err(|err| KibanError::invalid_pattern("artifact glob set", "*", err))?;
        let skipped_dirs: Vec<&str> = DEFAULT_SKIPPED_WALK_DIRS
            .iter()
            .copied()
            .filter(|dir_name| {
                !group.iter().any(|(pat_idx, _)| {
                    patterns
                        .get(*pat_idx)
                        .is_some_and(|raw| raw.contains(dir_name))
                })
            })
            .collect();
        let mut group_hits: Vec<BTreeMap<String, PathBuf>> = vec![BTreeMap::new(); group.len()];
        walk_matching_globset(
            repo_root,
            &walk_root,
            &glob_set,
            &skipped_dirs,
            &mut group_hits,
        );
        for ((pat_idx, _), hits) in group.into_iter().zip(group_hits) {
            if let Some(slot) = per_pattern_hits.get_mut(pat_idx) {
                for (rel, abs) in hits {
                    slot.push((abs, rel));
                }
            }
        }
    }

    let mut matched = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut missing = Vec::new();
    for (raw, hits) in patterns.iter().zip(per_pattern_hits) {
        if hits.is_empty() {
            missing.push(raw.clone());
        } else {
            for (abs, rel) in hits {
                if seen.insert(abs.to_string_lossy().into_owned()) {
                    matched.push((abs, rel));
                }
            }
        }
    }

    Ok(ExpandedArtifacts { matched, missing })
}

fn literal_glob_prefix(raw: &str) -> PathBuf {
    let mut prefix = PathBuf::new();
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if has_glob_meta(segment) {
            break;
        }
        prefix.push(segment);
    }
    prefix
}

fn walk_matching_globset(
    repo_root: &Path,
    dir: &Path,
    glob_set: &GlobSet,
    skipped_dirs: &[&str],
    group_hits: &mut [BTreeMap<String, PathBuf>],
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            let is_skipped = entry
                .file_name()
                .to_str()
                .is_some_and(|name| skipped_dirs.contains(&name));
            if !is_skipped {
                walk_matching_globset(repo_root, &path, glob_set, skipped_dirs, group_hits);
            }
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(repo_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            for matched_idx in glob_set.matches(&rel) {
                if let Some(slot) = group_hits.get_mut(matched_idx) {
                    slot.insert(rel.clone(), path.clone());
                }
            }
        }
    }
}

fn has_glob_meta(raw: &str) -> bool {
    raw.contains('*') || raw.contains('?') || raw.contains('[') || raw.contains('{')
}

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}

const fn first_line_span() -> Span {
    Span {
        line: 1,
        column: 1,
        end_line: 1,
        end_column: 1,
        byte_start: 0,
        byte_end: 0,
    }
}
