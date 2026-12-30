//! Import sorter that emits minimal [`EditPlan`] diffs.

mod extract;
mod lang_parse;
mod merge;
mod model;
mod sort;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use kiban_core::{
    diagnostic::{Diagnostic, Span, TextEdit},
    error::KibanError,
    plan::{ByteEdit, EditPlan, FileEditPlan, OrganizeImportsConfig, Severity},
};
use kiban_syntax::{Parser, Tree, lang::Language};

use self::{
    extract::{collect_used_identifiers, extract_import_region},
    merge::organize_region,
};
pub use self::{
    model::{
        ImportBindings, ImportEntry, ImportGroup, ImportOrigin, ImportRegion, ImportSpan,
        TsSpecifier, TsStatementSyntax,
    },
    sort::{SortDetectionReport, compare_paths, count_inversions, detect_sort_comparator},
};

/// Rule ID for import sort checks and edits.
pub const ORGANIZE_IMPORTS_RULE: &str = "imports/organize";

/// Output when sorting imports changes a file.
#[derive(Debug, Clone, PartialEq)]
pub struct OrganizeOutcome {
    /// Minimal byte edit covering the changed import span.
    pub edit: ByteEdit,
    /// Quick-fix edit aligned to the same byte span.
    pub fix: TextEdit,
    /// Verified single-file edit plan with `BLAKE3` guard and diff.
    pub file_plan: FileEditPlan,
    /// Sort order choice and score breakdown.
    pub detection: Option<SortDetectionReport>,
}

/// Sorts leading imports in an already-parsed Tree-sitter `tree`.
///
/// Returns `Ok(None)` if there are no leading imports or nothing changed.
///
/// # Errors
///
/// Returns [`KibanError`] if `config` is invalid or the edit plan fails.
pub fn organize_imports_in_tree(
    lang: Language,
    rel_path: &str,
    tree: &Tree,
    source: &str,
    config: &OrganizeImportsConfig,
) -> Result<Option<OrganizeOutcome>, KibanError> {
    config.validate()?;
    let Some(region) = extract_import_region(lang, tree, source) else {
        return Ok(None);
    };
    let used = config
        .remove_unused
        .then(|| collect_used_identifiers(tree, source, (region.byte_start, region.byte_end)));
    let (rendered, detection) = organize_region(&region, config, used.as_ref());
    let original_slice = source.get(region.byte_start..region.byte_end).unwrap_or("");
    if rendered == original_slice {
        Ok(None)
    } else {
        let (edit, fix) = minimal_edits(source, region.byte_start, region.byte_end, &rendered);
        let file_plan = FileEditPlan::new(PathBuf::from(rel_path), source, vec![edit.clone()])?;
        Ok(
            (!file_plan.unified_diff.is_empty()).then_some(OrganizeOutcome {
                edit,
                fix,
                file_plan,
                detection,
            }),
        )
    }
}

/// Parses `source` for `rel_path` and sorts its leading imports.
///
/// Returns `Ok(None)` if the language is skipped or nothing changed.
///
/// # Errors
///
/// Returns [`KibanError`] if `config` is invalid or parsing fails.
pub fn organize_imports_for_buffer(
    rel_path: &str,
    source: &str,
    config: &OrganizeImportsConfig,
) -> Result<Option<OrganizeOutcome>, KibanError> {
    config.validate()?;
    let Some((lang, grammar)) = Language::from_path(Path::new(rel_path))
        .and_then(|lang| lang.try_grammar().map(|grammar| (lang, grammar)))
    else {
        return Ok(None);
    };
    let mut parser = Parser::new();
    parser
        .set_language(&grammar)
        .map_err(|err| KibanError::grammar(lang.as_str(), err))?;
    let tree = parser
        .parse(source.as_bytes(), None)
        .ok_or_else(|| KibanError::operation("tree-sitter parse", rel_path))?;
    organize_imports_in_tree(lang, rel_path, &tree, source, config)
}

/// Builds a [`Diagnostic`] with the exact [`TextEdit`] for an
/// [`OrganizeOutcome`].
#[must_use]
pub fn organize_imports_diagnostic(
    rel_path: &str,
    source: &str,
    outcome: &OrganizeOutcome,
    severity: Severity,
) -> Diagnostic {
    let span = span_for_byte_range(source, outcome.edit.start, outcome.edit.end);
    let note = outcome.detection.as_ref().map(|rep| {
        if rep.used_fallback {
            format!(
                "sort order: {} (fallback below confidence floor; top score {:.2})",
                rep.chosen.as_str(),
                rep.top_score
            )
        } else {
            format!(
                "sort order: {} (score {:.2})",
                rep.chosen.as_str(),
                rep.top_score
            )
        }
    });
    Diagnostic {
        rule_id: ORGANIZE_IMPORTS_RULE.to_owned(),
        severity,
        path: rel_path.to_owned(),
        span,
        message: "imports are not organized according to active style rules".to_owned(),
        note,
        fix: Some(outcome.fix.clone()),
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}

/// Returns `true` when `lang` has leading-import organization support.
#[must_use]
pub const fn supports_import_organization(lang: Language) -> bool {
    matches!(
        lang,
        Language::TypeScript
            | Language::Tsx
            | Language::Rust
            | Language::Go
            | Language::Swift
            | Language::Luau
    )
}

/// Evaluates import sorting on a parsed tree and returns a diagnostic if any
/// edit is needed.
#[must_use]
pub(super) fn maybe_organize_imports_diagnostic(
    lang: Language,
    rel_path: &str,
    tree: &Tree,
    source: &[u8],
    config: &OrganizeImportsConfig,
    severity: Severity,
) -> Option<Diagnostic> {
    if !config.enabled {
        return None;
    }
    let source_str = str::from_utf8(source).ok()?;
    let outcome = organize_imports_in_tree(lang, rel_path, tree, source_str, config).ok()??;
    Some(organize_imports_diagnostic(
        rel_path, source_str, &outcome, severity,
    ))
}

/// Wraps per-file import edits into one [`EditPlan`].
#[must_use]
pub fn organize_imports_edit_plan(files: Vec<FileEditPlan>) -> EditPlan {
    EditPlan {
        id: ORGANIZE_IMPORTS_RULE.to_owned(),
        summary: format!("organize imports in {} file(s)", files.len()),
        confidence: 1.0,
        files,
        evidence: Some("tree-sitter".to_owned()),
    }
}

fn minimal_edits(
    source: &str,
    region_start: usize,
    region_end: usize,
    rendered: &str,
) -> (ByteEdit, TextEdit) {
    let original = source.get(region_start..region_end).unwrap_or("");
    let orig_lines: Vec<&str> = original.split_inclusive('\n').collect();
    let next_lines: Vec<&str> = rendered.split_inclusive('\n').collect();

    let mut prefix_lines = 0usize;
    while prefix_lines < orig_lines.len()
        && prefix_lines < next_lines.len()
        && orig_lines.get(prefix_lines) == next_lines.get(prefix_lines)
    {
        prefix_lines += 1;
    }

    let mut orig_tail = orig_lines.len();
    let mut next_tail = next_lines.len();
    while orig_tail > prefix_lines
        && next_tail > prefix_lines
        && orig_lines.get(orig_tail - 1) == next_lines.get(next_tail - 1)
    {
        orig_tail -= 1;
        next_tail -= 1;
    }

    let prefix_bytes: usize = orig_lines
        .get(..prefix_lines)
        .unwrap_or(&[])
        .iter()
        .map(|line| line.len())
        .sum();
    let suffix_bytes: usize = orig_lines
        .get(orig_tail..)
        .unwrap_or(&[])
        .iter()
        .map(|line| line.len())
        .sum();

    let start = region_start + prefix_bytes;
    let end = region_end.saturating_sub(suffix_bytes).max(start);
    let replacement: String = next_lines
        .get(prefix_lines..next_tail)
        .unwrap_or(&[])
        .iter()
        .copied()
        .collect();

    let byte_edit = ByteEdit {
        start,
        end,
        replacement: replacement.clone(),
    };
    let text_edit = TextEdit {
        byte_start: start,
        byte_end: end,
        replacement,
    };
    (byte_edit, text_edit)
}

fn span_for_byte_range(source: &str, byte_start: usize, byte_end: usize) -> Span {
    let (line, column) = line_col_at(source, byte_start);
    let (end_line, end_column) = line_col_at(source, byte_end);
    Span {
        line,
        column,
        end_line,
        end_column,
        byte_start,
        byte_end,
    }
}

fn line_col_at(source: &str, byte_offset: usize) -> (usize, usize) {
    let clamped = source.floor_char_boundary(byte_offset);
    let prefix = source.get(..clamped).unwrap_or(source);
    let mut line = 1usize;
    let mut col = 1usize;
    for ch in prefix.chars() {
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}
