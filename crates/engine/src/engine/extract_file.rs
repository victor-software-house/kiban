//! Pure multi-file `extract-to-file` planner.
//!
//! Moves top-level items from a source file to a new or existing target file.
//! Builds one [`EditPlan`] with import splits, top headers, access updates,
//! Rust `mod` lines, re-exports, and caller updates.

mod assemble;
mod callers;
mod decls;
mod headers;
mod imports;
#[cfg(all(test, feature = "full"))]
mod tests;
mod visibility;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use bok::Builder;
use kiban_core::{
    error::KibanError,
    plan::{EditPlan, ExtractToFileConfig},
};
use kiban_syntax::{Parser, Tree, lang::Language};
use serde::{Deserialize, Serialize};

use self::{
    assemble::{AssemblyContext, assemble_extract_outcome},
    decls::{import_statement_spans, scan_identifier_uses},
    headers::extract_leading_headers,
    imports::{ImportSplitInput, split_imports},
    visibility::{TargetFileState, plan_cross_references},
};
pub use self::{
    decls::{DeclVisibility, TopLevelDecl, list_top_level_decls},
    imports::ImportSplitSummary,
};

/// Default offline Tree-sitter confidence score.
pub const OFFLINE_EXTRACT_CONFIDENCE: f32 = 0.85;
/// Raised confidence score when an LSP confirms symbol uses.
pub const LSP_VERIFIED_EXTRACT_CONFIDENCE: f32 = 0.97;

/// Inputs for [`plan_extract_to_file`].
#[derive(Debug, Clone, Builder)]
pub struct ExtractFileRequest<'a> {
    /// Repo-relative POSIX path of the source file.
    pub source_path: &'a str,
    /// Repo-relative POSIX path of the target file (new or existing).
    pub target_path: &'a str,
    /// Top-level item names to move.
    pub symbols: &'a [String],
    /// Snapshot of workspace files (`rel_path -> utf8 source`).
    pub workspace_sources: &'a BTreeMap<String, String>,
    /// Extra symbol names used by kept code, such as from an LSP.
    pub extra_kept_uses: &'a BTreeSet<String>,
}

/// Pure result returned by [`plan_extract_to_file`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractFilePlanResult {
    /// True when a safe [`EditPlan`] was produced.
    pub applicable: bool,
    /// Clear explanation when the move was blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    /// Names of moved top-level items (including paired inherent impls).
    pub moved_symbols: Vec<String>,
    /// Three-way summary of source import splitting (`adds`, `deletes`,
    /// `retained`).
    pub import_split: ImportSplitSummary,
    /// Copied leading header text when creating a new target file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied_header: Option<String>,
    /// Non-blocking warnings (for example boundary warnings under `"warn"`
    /// mode).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Generated pure multi-file [`EditPlan`] when `applicable` is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_plan: Option<EditPlan>,
}

/// Lists all top-level extractable declarations in `source` for `lang`.
///
/// # Errors
///
/// Fails with [`KibanError::Grammar`] if the language grammar is unavailable.
pub fn list_extractable_decls(
    lang: Language,
    source: &str,
) -> Result<Vec<TopLevelDecl>, KibanError> {
    let tree = parse_source(lang, source)?;
    Ok(list_top_level_decls(&tree, source, lang))
}

/// Returns all top-level declarations overlapping `[byte_start, byte_end]` in
/// `source`.
///
/// # Errors
///
/// Fails with [`KibanError::Grammar`] if the language grammar is unavailable.
pub fn decls_in_byte_range(
    lang: Language,
    source: &str,
    byte_start: usize,
    byte_end: usize,
) -> Result<Vec<TopLevelDecl>, KibanError> {
    let all = list_extractable_decls(lang, source)?;
    Ok(all
        .into_iter()
        .filter(|decl| !decl.is_inherent_impl)
        .filter(|decl| decl.end_byte >= byte_start && decl.full_start <= byte_end)
        .collect())
}

struct ValidatedRequest<'a> {
    source_path: String,
    target_path: String,
    source_text: &'a str,
    existing_target_text: Option<&'a str>,
    lang: Language,
}

fn validate_request<'a>(
    req: &ExtractFileRequest<'a>,
    config: &ExtractToFileConfig,
) -> Result<ValidatedRequest<'a>, String> {
    let source_path = normalize_rel(req.source_path);
    let target_path = normalize_rel(req.target_path);
    match (
        source_path == target_path,
        req.symbols.is_empty(),
        req.workspace_sources.get(&source_path),
        req.workspace_sources.get(&target_path),
    ) {
        (true, _, _, _) => Err("source and target paths are identical".to_owned()),
        (_, true, _, _) => Err("at least one `--symbol` is required".to_owned()),
        (_, _, None, _) => Err(format!(
            "source file `{source_path}` not found in workspace"
        )),
        (_, _, _, Some(_)) if !config.allow_existing_target => Err(format!(
            "target file `{target_path}` already exists and allow_existing_target is false"
        )),
        (false, false, Some(source_text), existing_target_text) => {
            let lang = Language::detect(Path::new(&source_path), source_text.as_bytes())
                .ok_or_else(|| format!("unsupported source language for `{source_path}`"))?;
            Ok(ValidatedRequest {
                source_path,
                target_path,
                source_text: source_text.as_str(),
                existing_target_text: existing_target_text.map(String::as_str),
                lang,
            })
        }
    }
}

/// Plans a cross-file move of `req.symbols` from `req.source_path` to
/// `req.target_path` without disk writes.
///
/// # Errors
///
/// Fails with [`KibanError`] on bad languages, bad `header_patterns` regexes,
/// or bad byte-edit spans.
pub fn plan_extract_to_file(
    req: &ExtractFileRequest<'_>,
    config: &ExtractToFileConfig,
) -> Result<ExtractFilePlanResult, KibanError> {
    let ValidatedRequest {
        source_path,
        target_path,
        source_text,
        existing_target_text,
        lang,
    } = match validate_request(req, config) {
        Ok(valid) => valid,
        Err(reason) => return Ok(blocked(reason)),
    };

    let source_tree = parse_source(lang, source_text)?;
    let existing_target_tree = existing_target_text
        .map(|text| parse_source(lang, text))
        .transpose()?;

    let all_decls = list_top_level_decls(&source_tree, source_text, lang);
    let requested: BTreeSet<&str> = req.symbols.iter().map(String::as_str).collect();
    if let Some(missing) = requested.iter().find(|sym| {
        !all_decls
            .iter()
            .any(|decl| !decl.is_inherent_impl && decl.name == **sym)
    }) {
        return Ok(blocked(format!(
            "symbol `{missing}` not found as a top-level item in `{source_path}`"
        )));
    }

    let (moved_decls, kept_decls) = partition_decls(&all_decls, &requested);
    let moved_spans: Vec<(usize, usize)> = moved_decls
        .iter()
        .map(|decl| (decl.full_start, decl.end_byte))
        .collect();
    let decl_name_starts: BTreeSet<usize> =
        all_decls.iter().map(|decl| decl.name_byte_start).collect();
    let import_spans = import_statement_spans(&source_tree, lang);
    let (used_by_moved, mut used_by_kept) = scan_identifier_uses(
        &source_tree,
        source_text,
        &moved_spans,
        &import_spans,
        &decl_name_starts,
    );
    used_by_kept.extend(req.extra_kept_uses.iter().cloned());

    let import_plan = split_imports(&ImportSplitInput {
        lang,
        source_path: &source_path,
        target_path: &target_path,
        source_text,
        source_tree: &source_tree,
        existing_target: existing_target_text.zip(existing_target_tree.as_ref()),
        used_by_moved: &used_by_moved,
        used_by_kept: &used_by_kept,
    });

    let target_state = if existing_target_text.is_some() {
        TargetFileState::ExistingFile
    } else {
        TargetFileState::NewFile
    };
    let cross_refs = match plan_cross_references(
        lang,
        &source_path,
        &target_path,
        target_state,
        &moved_decls,
        &kept_decls,
        &used_by_moved,
        &used_by_kept,
        req.workspace_sources,
        config,
    ) {
        Ok(plan) => plan,
        Err(reason) => return Ok(blocked(reason)),
    };

    let copied_header = if existing_target_text.is_none() {
        extract_leading_headers(source_text, lang, config)?
    } else {
        None
    };

    let first_decl_start = all_decls
        .iter()
        .map(|decl| decl.full_start)
        .min()
        .unwrap_or(source_text.len());

    assemble_extract_outcome(
        AssemblyContext {
            lang,
            source_path: &source_path,
            target_path: &target_path,
            source_text,
            existing_target: existing_target_text.zip(existing_target_tree.as_ref()),
            first_decl_start,
            moved_decls: &moved_decls,
            workspace_sources: req.workspace_sources,
            config,
        },
        import_plan,
        &cross_refs,
        copied_header,
    )
}

fn partition_decls<'a>(
    all_decls: &'a [TopLevelDecl],
    requested: &BTreeSet<&str>,
) -> (Vec<&'a TopLevelDecl>, Vec<&'a TopLevelDecl>) {
    let mut moved = Vec::new();
    let mut kept = Vec::new();
    for decl in all_decls {
        if requested.contains(decl.name.as_str()) {
            moved.push(decl);
        } else {
            kept.push(decl);
        }
    }
    (moved, kept)
}

fn blocked(reason: impl Into<String>) -> ExtractFilePlanResult {
    ExtractFilePlanResult {
        applicable: false,
        blocked_reason: Some(reason.into()),
        moved_symbols: Vec::new(),
        import_split: ImportSplitSummary::default(),
        copied_header: None,
        warnings: Vec::new(),
        edit_plan: None,
    }
}

fn parse_source(lang: Language, source: &str) -> Result<Tree, KibanError> {
    let grammar = lang
        .try_grammar()
        .ok_or_else(|| KibanError::grammar(lang.as_str(), "grammar feature not enabled"))?;
    let mut parser = Parser::new();
    parser
        .set_language(&grammar)
        .map_err(|err| KibanError::grammar(lang.as_str(), err))?;
    parser
        .parse(source.as_bytes(), None)
        .ok_or_else(|| KibanError::grammar(lang.as_str(), "parser returned no tree"))
}

fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}
