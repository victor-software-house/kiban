//! File edits for `kiban check --fix`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use kiban_core::diagnostic::{Diagnostic, TextEdit};
use kiban_core::error::KibanError;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Count of files and edits written by [`apply_fixes`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixReport {
    /// Files updated on disk.
    pub files_modified: usize,
    /// Text edits written to disk.
    pub edits_applied: usize,
    /// Files skipped because they resolve outside the repository root.
    pub files_skipped: usize,
    /// Per-file I/O failures recorded while remaining files kept running.
    pub errors: Vec<String>,
}

enum FileFixOutcome {
    SkippedOutsideRepo,
    Applied(usize),
}

/// Writes [`TextEdit`] fixes to disk for each file.
///
/// Sorts edits by byte range and skips overlaps. Writes each changed file to a
/// sibling temp file and renames it in place.
///
/// # Errors
///
/// Fails with [`KibanError::Io`] when a file cannot be read or renamed.
pub fn apply_fixes(repo_root: &Path, diagnostics: &[Diagnostic]) -> Result<FixReport, KibanError> {
    let mut by_path: BTreeMap<&str, Vec<&TextEdit>> = BTreeMap::new();
    for diag in diagnostics {
        if let Some(edit) = &diag.fix {
            by_path.entry(diag.path.as_str()).or_default().push(edit);
        }
    }

    let canonical_root =
        fs::canonicalize(repo_root).map_err(|err| KibanError::io(repo_root, err))?;

    let mut report = FixReport::default();
    for (rel_path, edits) in by_path {
        let full_path = repo_root.join(rel_path);
        match apply_file_edits(&canonical_root, &full_path, edits) {
            Ok(FileFixOutcome::SkippedOutsideRepo) => report.files_skipped += 1,
            Ok(FileFixOutcome::Applied(applied)) if applied > 0 => {
                report.files_modified += 1;
                report.edits_applied += applied;
            }
            Ok(FileFixOutcome::Applied(_)) => {}
            Err(err) => report.errors.push(err.to_string()),
        }
    }

    Ok(report)
}

fn apply_file_edits(
    canonical_root: &Path,
    path: &Path,
    mut edits: Vec<&TextEdit>,
) -> Result<FileFixOutcome, KibanError> {
    let Some(resolved) = resolve_confined_target(canonical_root, path)? else {
        return Ok(FileFixOutcome::SkippedOutsideRepo);
    };
    let original = fs::read(&resolved).map_err(|err| KibanError::io(path, err))?;

    edits.sort_by(|a, b| {
        a.byte_start
            .cmp(&b.byte_start)
            .then_with(|| a.byte_end.cmp(&b.byte_end))
    });

    let mut selected: Vec<&TextEdit> = Vec::with_capacity(edits.len());
    let mut cursor = 0usize;
    for edit in edits {
        if edit.byte_start > edit.byte_end || edit.byte_end > original.len() {
            continue;
        }
        if edit.byte_start < cursor {
            continue;
        }
        selected.push(edit);
        cursor = edit.byte_end;
    }

    if selected.is_empty() {
        return Ok(FileFixOutcome::Applied(0));
    }

    let mut updated = original.clone();
    for edit in selected.iter().rev() {
        updated.splice(
            edit.byte_start..edit.byte_end,
            edit.replacement.as_bytes().iter().copied(),
        );
    }

    if updated == original {
        return Ok(FileFixOutcome::Applied(0));
    }

    atomic_write(&resolved, &updated)?;
    Ok(FileFixOutcome::Applied(selected.len()))
}

fn resolve_confined_target(
    canonical_root: &Path,
    target: &Path,
) -> Result<Option<PathBuf>, KibanError> {
    let resolved = fs::canonicalize(target).map_err(|err| KibanError::io(target, err))?;
    Ok(resolved.starts_with(canonical_root).then_some(resolved))
}

fn atomic_write(resolved: &Path, bytes: &[u8]) -> Result<(), KibanError> {
    let parent = resolved.parent().unwrap_or_else(|| Path::new("."));
    let file_name = resolved
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = process::id();
    let temp_path = parent.join(format!(".{file_name}.kiban-fix.{pid}.{seq}"));

    let original_perms = fs::metadata(resolved).ok().map(|meta| meta.permissions());

    if let Err(err) = fs::write(&temp_path, bytes) {
        let _ = fs::remove_file(&temp_path);
        return Err(KibanError::io(&temp_path, err));
    }

    if let Some(perms) = original_perms {
        let _ = fs::set_permissions(&temp_path, perms);
    }

    if let Err(err) = fs::rename(&temp_path, resolved) {
        let _ = fs::remove_file(&temp_path);
        return Err(KibanError::io(resolved, err));
    }

    Ok(())
}
