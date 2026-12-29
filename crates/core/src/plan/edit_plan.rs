//! Immutable, JSON-ready `EditPlan` abstract data type shared across CLI
//! dry-run diffs, atomic autofixes, `kiban-stm` rewrites, and lazy LSP actions.

#[cfg(test)]
mod tests;

use std::{
    fmt::Write as _,
    fs,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{error::KibanError, private_io::write_atomic};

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

impl ByteEdit {
    /// Builds a replacement edit covering `start..end` with `replacement`.
    #[must_use]
    pub fn replace(start: usize, end: usize, replacement: impl Into<String>) -> Self {
        Self {
            start,
            end,
            replacement: replacement.into(),
        }
    }
}

/// Verified, non-overlapping edits for a single file with a `BLAKE3` guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEditPlan {
    /// Repository-relative path to edit or create.
    pub file_path: PathBuf,
    /// Expected `BLAKE3` digest of file bytes before applying edits (hash of
    /// empty bytes when `is_new_file` is true).
    pub expected_content_hash: [u8; 32],
    /// Sorted, in-bounds, disjoint byte edits.
    pub edits: Vec<ByteEdit>,
    /// Unified diff preview rendered against the original file text.
    pub unified_diff: String,
    /// True when this plan creates a brand-new file rather than editing an
    /// existing file on disk.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_new_file: bool,
}

impl FileEditPlan {
    /// Checks `edits` against `original`, sorts them, checks for overlap
    /// and UTF-8 boundaries, and builds a unified diff preview.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError`] when any edit is out of bounds, splits
    /// a multi-byte UTF-8 character, or overlaps another edit.
    pub fn new(
        file_path: PathBuf,
        original: &str,
        mut edits: Vec<ByteEdit>,
    ) -> Result<Self, KibanError> {
        edits.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.end.cmp(&b.end)));

        let mut cursor = 0usize;
        for edit in &edits {
            validate_byte_edit(&file_path, original, edit, cursor)?;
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
            is_new_file: false,
        })
    }

    /// Creates a new-file plan that writes `content` to `file_path` and
    /// renders a unified diff against `/dev/null`.
    #[must_use]
    pub fn new_file(file_path: PathBuf, content: String) -> Self {
        let expected_content_hash = *blake3::hash(b"").as_bytes();
        let unified_diff = render_new_file_diff(&file_path, &content);
        let edits = vec![ByteEdit {
            start: 0,
            end: 0,
            replacement: content,
        }];
        Self {
            file_path,
            expected_content_hash,
            edits,
            unified_diff,
            is_new_file: true,
        }
    }

    /// Applies this plan in memory after checking `original`'s `BLAKE3` hash.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Operation`] when `original` does not match
    /// `expected_content_hash`.
    pub fn apply_to_str(&self, original: &str) -> Result<String, KibanError> {
        let actual_hash = *blake3::hash(original.as_bytes()).as_bytes();
        if actual_hash != self.expected_content_hash {
            return Err(KibanError::operation(
                self.file_path.display().to_string(),
                "content hash mismatch: file changed before edit plan applied",
            ));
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
    /// Optional evidence tag describing how the plan was verified (for example
    /// `"tree-sitter"` or `"tree-sitter+lsp"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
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
    /// Creates an [`EditPlan`] with no attached verification evidence tag.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        summary: impl Into<String>,
        confidence: f32,
        files: Vec<FileEditPlan>,
    ) -> Self {
        Self {
            id: id.into(),
            summary: summary.into(),
            confidence,
            files,
            evidence: None,
        }
    }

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
            if file_plan.is_new_file {
                let target =
                    validate_new_file_target(repo_root, &canonical_root, &file_plan.file_path)?;
                let content = file_plan.apply_to_str("")?;
                staged.push((target, content.into_bytes(), file_plan.edits.len()));
                continue;
            }
            let full = repo_root.join(&file_plan.file_path);
            let resolved =
                fs::canonicalize(&full).map_err(|err| KibanError::io(&file_plan.file_path, err))?;
            if !resolved.starts_with(&canonical_root) {
                return Err(KibanError::operation(
                    file_plan.file_path.display().to_string(),
                    "edit target escapes repository root",
                ));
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

fn validate_byte_edit(
    file_path: &Path,
    original: &str,
    edit: &ByteEdit,
    cursor: usize,
) -> Result<(), KibanError> {
    let invalid_bounds = edit.start > edit.end || edit.end > original.len();
    let invalid_utf8 = !invalid_bounds
        && (!original.is_char_boundary(edit.start) || !original.is_char_boundary(edit.end));
    let overlaps = !invalid_bounds && edit.start < cursor;

    match (invalid_bounds, invalid_utf8, overlaps) {
        (true, _, _) => Err(KibanError::out_of_range(
            "edit span",
            format!("{}..{}", edit.start, edit.end),
            format!(
                "must lie within 0..={} for {}",
                original.len(),
                file_path.display()
            ),
        )),
        (false, true, _) => Err(KibanError::operation(
            file_path.display().to_string(),
            format!(
                "edit span {}..{} splits a UTF-8 character",
                edit.start, edit.end
            ),
        )),
        (false, false, true) => Err(KibanError::operation(
            file_path.display().to_string(),
            format!(
                "overlapping byte edit at {}..{} (previous ended at {cursor})",
                edit.start, edit.end
            ),
        )),
        (false, false, false) => Ok(()),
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

fn validate_new_file_target(
    repo_root: &Path,
    canonical_root: &Path,
    rel_path: &Path,
) -> Result<PathBuf, KibanError> {
    let escapes_rel = rel_path.is_absolute()
        || rel_path.components().any(|comp| {
            matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        });
    let full = repo_root.join(rel_path);
    match (escapes_rel, fs::symlink_metadata(&full).is_ok()) {
        (true, _) => Err(KibanError::operation(
            rel_path.display().to_string(),
            "edit target escapes repository root",
        )),
        (false, true) => Err(KibanError::operation(
            rel_path.display().to_string(),
            "new file target already exists on disk",
        )),
        (false, false) => {
            let mut ancestor = full.parent().unwrap_or(repo_root);
            while !ancestor.exists() {
                let Some(parent) = ancestor.parent() else {
                    break;
                };
                ancestor = parent;
            }
            let canon_ancestor =
                fs::canonicalize(ancestor).map_err(|err| KibanError::io(rel_path, err))?;
            if !canon_ancestor.starts_with(canonical_root) {
                return Err(KibanError::operation(
                    rel_path.display().to_string(),
                    "edit target escapes repository root",
                ));
            }
            let suffix = full
                .strip_prefix(ancestor)
                .map_err(|err| KibanError::operation(rel_path.display().to_string(), err))?;
            Ok(canon_ancestor.join(suffix))
        }
    }
}

fn render_new_file_diff(path: &Path, content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let display = path.to_string_lossy();
    let mut out = String::new();
    let _ = writeln!(out, "--- /dev/null");
    let _ = writeln!(out, "+++ b/{display}");
    let _ = writeln!(out, "@@ -0,0 +1,{} @@", lines.len());
    for line in lines {
        let _ = writeln!(out, "+{line}");
    }
    out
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
