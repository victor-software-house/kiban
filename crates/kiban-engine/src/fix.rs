//! Atomic non-overlapping diagnostic auto-fix application.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

use kiban_core::diagnostic::{Diagnostic, TextEdit};
use kiban_core::error::KibanError;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Summary of auto-fix edits written by [`apply_fixes`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FixReport {
    /// Number of repository files updated on disk.
    pub files_modified: usize,
    /// Number of non-overlapping text edits applied.
    pub edits_applied: usize,
}

/// Applies non-overlapping diagnostic [`TextEdit`] fixes atomically on disk.
///
/// Edits are sorted by byte range per file, skipping overlaps. Each updated
/// file replaces the original through a sibling temporary file.
///
/// # Errors
///
/// Fails with [`KibanError::Io`] when a target file cannot be read or replaced.
pub fn apply_fixes(repo_root: &Path, diagnostics: &[Diagnostic]) -> Result<FixReport, KibanError> {
    let mut by_path: BTreeMap<&str, Vec<&TextEdit>> = BTreeMap::new();
    for diag in diagnostics {
        if let Some(edit) = &diag.fix {
            by_path.entry(diag.path.as_str()).or_default().push(edit);
        }
    }

    let mut report = FixReport::default();
    for (rel_path, edits) in by_path {
        let full_path = repo_root.join(rel_path);
        let applied = apply_file_edits(&full_path, edits)?;
        if applied > 0 {
            report.files_modified += 1;
            report.edits_applied += applied;
        }
    }

    Ok(report)
}

fn apply_file_edits(path: &Path, mut edits: Vec<&TextEdit>) -> Result<usize, KibanError> {
    let original = fs::read(path).map_err(|err| KibanError::io(path, err))?;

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
        return Ok(0);
    }

    let mut updated = original.clone();
    for edit in selected.iter().rev() {
        updated.splice(
            edit.byte_start..edit.byte_end,
            edit.replacement.as_bytes().iter().copied(),
        );
    }

    if updated == original {
        return Ok(0);
    }

    atomic_write(path, &updated)?;
    Ok(selected.len())
}

fn atomic_write(target: &Path, bytes: &[u8]) -> Result<(), KibanError> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = process::id();
    let temp_path = parent.join(format!(".{file_name}.kiban-fix.{pid}.{seq}"));

    let original_perms = fs::metadata(target).ok().map(|meta| meta.permissions());

    if let Err(err) = fs::write(&temp_path, bytes) {
        let _ = fs::remove_file(&temp_path);
        return Err(KibanError::io(&temp_path, err));
    }

    if let Some(perms) = original_perms {
        let _ = fs::set_permissions(&temp_path, perms);
    }

    if let Err(err) = fs::rename(&temp_path, target) {
        let _ = fs::remove_file(&temp_path);
        return Err(KibanError::io(target, err));
    }

    Ok(())
}
