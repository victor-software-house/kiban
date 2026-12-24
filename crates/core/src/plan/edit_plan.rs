//! Immutable, JSON-ready `EditPlan` abstract data type shared across CLI
//! dry-run diffs, atomic autofixes, `kiban-stm` rewrites, and lazy LSP actions.

#[cfg(test)]
mod tests;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::KibanError;
use crate::private_io::write_atomic;

/// Default minimum confidence required before `kiban fix` writes edits.
pub const DEFAULT_FIX_MIN_CONFIDENCE: f32 = 0.85;

/// One half-open byte replacement span inside a UTF-8 source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteEdit {
    /// Start byte offset (inclusive).
    pub start: usize,
    /// End byte offset (exclusive).
    pub end: usize,
    /// Replacement UTF-8 text.
    pub replacement: String,
}

/// Verified, non-overlapping edits for a single file with a `BLAKE3` guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEditPlan {
    /// Repository-relative path to edit.
    pub file_path: PathBuf,
    /// Expected `BLAKE3` digest of file bytes before applying edits.
    pub expected_content_hash: [u8; 32],
    /// Sorted, in-bounds, disjoint byte edits.
    pub edits: Vec<ByteEdit>,
    /// Unified diff preview rendered against the original file text.
    pub unified_diff: String,
}

impl FileEditPlan {
    /// Checks `edits` against `original`, sorts them, checks for overlap
    /// and UTF-8 boundaries, and builds a unified diff preview.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Plan`] when any edit is out of bounds, splits
    /// a multi-byte UTF-8 character, or overlaps another edit.
    pub fn new(
        file_path: PathBuf,
        original: &str,
        mut edits: Vec<ByteEdit>,
    ) -> Result<Self, KibanError> {
        edits.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.end.cmp(&b.end)));

        let mut cursor = 0usize;
        for edit in &edits {
            if edit.start > edit.end || edit.end > original.len() {
                return Err(KibanError::Plan(format!(
                    "edit span {}..{} is out of bounds for {} (len {})",
                    edit.start,
                    edit.end,
                    file_path.display(),
                    original.len()
                )));
            }
            if !original.is_char_boundary(edit.start) || !original.is_char_boundary(edit.end) {
                return Err(KibanError::Plan(format!(
                    "edit span {}..{} splits a UTF-8 character in {}",
                    edit.start,
                    edit.end,
                    file_path.display()
                )));
            }
            if edit.start < cursor {
                return Err(KibanError::Plan(format!(
                    "overlapping byte edit at {}..{} in {} (previous ended at {cursor})",
                    edit.start,
                    edit.end,
                    file_path.display()
                )));
            }
            cursor = edit.end;
        }

        let expected_content_hash = *blake3::hash(original.as_bytes()).as_bytes();
        let updated = apply_verified_edits(original, &edits);
        let unified_diff = render_unified_diff(&file_path, original, &updated);

        Ok(Self {
            file_path,
            expected_content_hash,
            edits,
            unified_diff,
        })
    }

    /// Applies this plan in memory after checking `original`'s `BLAKE3` hash.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Eval`] when `original` does not match
    /// `expected_content_hash`.
    pub fn apply_to_str(&self, original: &str) -> Result<String, KibanError> {
        let actual_hash = *blake3::hash(original.as_bytes()).as_bytes();
        if actual_hash != self.expected_content_hash {
            return Err(KibanError::Eval(format!(
                "content hash mismatch for {}: file changed before edit plan applied",
                self.file_path.display()
            )));
        }
        Ok(apply_verified_edits(original, &self.edits))
    }
}

/// Immutable, multi-file edit plan with confidence score and summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditPlan {
    /// Stable identifier (for example rule ID or refactor slug).
    pub id: String,
    /// Short summary describing what this plan changes.
    pub summary: String,
    /// Confidence score in `[0.0, 1.0]`.
    pub confidence: f32,
    /// Ordered per-file edit plans.
    pub files: Vec<FileEditPlan>,
}

/// Summary produced after writing an [`EditPlan`] to disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EditApplyOutcome {
    /// Number of files updated on disk.
    pub files_modified: usize,
    /// Total byte edits applied across modified files.
    pub edits_applied: usize,
    /// True when the plan was skipped due to confidence below the floor.
    pub skipped_low_confidence: bool,
}

impl EditPlan {
    /// Returns the combined unified diff across all planned files.
    #[must_use]
    pub fn combined_diff(&self) -> String {
        let mut out = String::new();
        for file in &self.files {
            if !file.unified_diff.is_empty() {
                out.push_str(&file.unified_diff);
            }
        }
        out
    }

    /// Verifies every file's `BLAKE3` hash before atomically writing any file.
    ///
    /// If any target file changed on disk, zero files are modified.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError`] when any path escapes `repo_root`, fails hash
    /// verification, or fails atomic write.
    pub fn apply_atomic(
        &self,
        repo_root: &Path,
        min_confidence: f32,
    ) -> Result<EditApplyOutcome, KibanError> {
        if self.confidence < min_confidence {
            return Ok(EditApplyOutcome {
                files_modified: 0,
                edits_applied: 0,
                skipped_low_confidence: true,
            });
        }
        let canonical_root =
            fs::canonicalize(repo_root).map_err(|err| KibanError::io(repo_root, err))?;

        // Phase 1: verify all files and prepare updated bytes before writing
        // any file.
        let mut staged: Vec<(PathBuf, Vec<u8>, usize)> = Vec::with_capacity(self.files.len());
        for file_plan in &self.files {
            let full = repo_root.join(&file_plan.file_path);
            let resolved =
                fs::canonicalize(&full).map_err(|err| KibanError::io(&file_plan.file_path, err))?;
            if !resolved.starts_with(&canonical_root) {
                return Err(KibanError::Eval(format!(
                    "edit target escapes repository root: {}",
                    file_plan.file_path.display()
                )));
            }
            let raw = fs::read_to_string(&resolved)
                .map_err(|err| KibanError::io(&file_plan.file_path, err))?;
            let updated = file_plan.apply_to_str(&raw)?;
            if updated != raw {
                staged.push((resolved, updated.into_bytes(), file_plan.edits.len()));
            }
        }

        // Phase 2: write every verified file atomically.
        let mut edits_applied = 0usize;
        for (resolved, bytes, count) in &staged {
            write_atomic(resolved, bytes)?;
            edits_applied += *count;
        }
        Ok(EditApplyOutcome {
            files_modified: staged.len(),
            edits_applied,
            skipped_low_confidence: false,
        })
    }
}

fn apply_verified_edits(original: &str, edits: &[ByteEdit]) -> String {
    let mut bytes = original.as_bytes().to_vec();
    for edit in edits.iter().rev() {
        bytes.splice(
            edit.start..edit.end,
            edit.replacement.as_bytes().iter().copied(),
        );
    }
    String::from_utf8(bytes).unwrap_or_else(|_| original.to_owned())
}

fn render_unified_diff(path: &Path, original: &str, updated: &str) -> String {
    if original == updated {
        return String::new();
    }
    let old_lines: Vec<&str> = original.lines().collect();
    let new_lines: Vec<&str> = updated.lines().collect();

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines.get(prefix) == new_lines.get(prefix)
    {
        prefix += 1;
    }

    let mut old_end = old_lines.len();
    let mut new_end = new_lines.len();
    while old_end > prefix
        && new_end > prefix
        && old_lines.get(old_end - 1) == new_lines.get(new_end - 1)
    {
        old_end -= 1;
        new_end -= 1;
    }

    let ctx_start = prefix.saturating_sub(2);
    let old_ctx_end = (old_end + 2).min(old_lines.len());
    let new_ctx_end = (new_end + 2).min(new_lines.len());

    let display = path.to_string_lossy();
    let mut out = String::new();
    let _ = writeln!(out, "--- a/{display}");
    let _ = writeln!(out, "+++ b/{display}");
    let _ = writeln!(
        out,
        "@@ -{},{} +{},{} @@",
        ctx_start + 1,
        old_ctx_end.saturating_sub(ctx_start),
        ctx_start + 1,
        new_ctx_end.saturating_sub(ctx_start)
    );
    for line in old_lines.get(ctx_start..prefix).unwrap_or(&[]) {
        let _ = writeln!(out, " {line}");
    }
    for line in old_lines.get(prefix..old_end).unwrap_or(&[]) {
        let _ = writeln!(out, "-{line}");
    }
    for line in new_lines.get(prefix..new_end).unwrap_or(&[]) {
        let _ = writeln!(out, "+{line}");
    }
    for line in old_lines.get(old_end..old_ctx_end).unwrap_or(&[]) {
        let _ = writeln!(out, " {line}");
    }
    out
}
