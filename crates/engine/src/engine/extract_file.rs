//! Pure multi-file `extract-to-file` planner.
//!
//! Moves top-level items from a source file to a new or existing target file.
//! Builds one [`EditPlan`] with import splits, top headers, access updates,
//! Rust `mod` lines, re-exports, and caller updates.

mod callers;
mod decls;
mod headers;
mod imports;
#[cfg(all(test, feature = "full"))]
mod tests;
mod visibility;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use bok::Builder;
use kiban_core::{
    error::KibanError,
    plan::{ByteEdit, EditPlan, ExtractToFileConfig, FileEditPlan},
};
use kiban_syntax::{Parser, Tree, lang::Language};
use serde::{Deserialize, Serialize};

use self::{
    callers::plan_caller_updates,
    decls::{import_statement_spans, scan_identifier_uses},
    headers::extract_leading_headers,
    imports::{ImportSplitInput, ImportSplitPlan, render_go_import_block, split_imports},
    visibility::{
        CrossRefPlan, TargetFileState, advance_rust_attr_depth, plan_cross_references,
        rust_mod_insertion_edit,
    },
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

#[derive(Clone, Copy)]
struct AssemblyContext<'a> {
    lang: Language,
    source_path: &'a str,
    target_path: &'a str,
    source_text: &'a str,
    existing_target: Option<(&'a str, &'a Tree)>,
    first_decl_start: usize,
    moved_decls: &'a [&'a TopLevelDecl],
    workspace_sources: &'a BTreeMap<String, String>,
    config: &'a ExtractToFileConfig,
}

fn assemble_extract_outcome(
    ctx: AssemblyContext<'_>,
    import_plan: ImportSplitPlan,
    cross_refs: &CrossRefPlan,
    copied_header: Option<String>,
) -> Result<ExtractFilePlanResult, KibanError> {
    let source_plan = build_source_file_plan(ctx, &import_plan, cross_refs)?;
    let moved_blocks = render_moved_decls(
        ctx.source_text,
        ctx.moved_decls,
        &cross_refs.moved_visibility_prefixes,
    );

    let mut target_imports = import_plan.target_imports;
    for extra in &cross_refs.target_additions {
        if !target_imports.contains(extra) {
            target_imports.push(extra.clone());
        }
    }

    let target_plan = if let Some((existing_text, existing_tree)) = ctx.existing_target {
        build_existing_target_plan(
            ctx.lang,
            ctx.target_path,
            existing_text,
            existing_tree,
            &target_imports,
            &moved_blocks,
        )?
    } else {
        let content = render_new_target_file(
            ctx.lang,
            ctx.source_text,
            ctx.target_path,
            copied_header.as_deref(),
            &target_imports,
            &moved_blocks,
        );
        FileEditPlan::new_file(PathBuf::from(ctx.target_path), content)
    };

    let mut file_plans = vec![source_plan, target_plan];
    file_plans.extend(build_external_file_plans(ctx, cross_refs)?);

    let moved_symbols: Vec<String> = ctx
        .moved_decls
        .iter()
        .filter(|decl| !decl.is_inherent_impl)
        .map(|decl| decl.name.clone())
        .collect();
    let edit_plan = EditPlan {
        id: format!("kiban/refactor/extract-file/{}", moved_symbols.join("+")),
        summary: format!(
            "move {} from {} to {}",
            moved_symbols.join(", "),
            ctx.source_path,
            ctx.target_path
        ),
        confidence: OFFLINE_EXTRACT_CONFIDENCE,
        files: file_plans,
        evidence: Some("tree-sitter".to_owned()),
    };

    Ok(ExtractFilePlanResult {
        applicable: true,
        blocked_reason: None,
        moved_symbols,
        import_split: import_plan.summary,
        copied_header,
        warnings: Vec::new(),
        edit_plan: Some(edit_plan),
    })
}

fn build_source_file_plan(
    ctx: AssemblyContext<'_>,
    import_plan: &ImportSplitPlan,
    cross_refs: &CrossRefPlan,
) -> Result<FileEditPlan, KibanError> {
    let mut source_edits = import_plan.source_edits.clone();
    source_edits.extend(cross_refs.kept_visibility_edits.iter().cloned());
    if !cross_refs.source_additions.is_empty() {
        let insert_at = compute_source_insert_pos(
            ctx.lang,
            ctx.source_text,
            import_plan.last_import_end,
            ctx.first_decl_start,
        );
        let mut replacement = cross_refs.source_additions.join("\n");
        let _ = writeln!(replacement);
        if insert_at < ctx.source_text.len()
            && !ctx
                .source_text
                .get(insert_at..)
                .unwrap_or("")
                .starts_with('\n')
        {
            let _ = writeln!(replacement);
        }
        source_edits.push(ByteEdit {
            start: insert_at,
            end: insert_at,
            replacement,
        });
    }
    for decl in ctx.moved_decls {
        let end = consume_decl_trailing_space(ctx.source_text, decl.end_byte);
        source_edits.push(ByteEdit {
            start: decl.full_start,
            end,
            replacement: String::new(),
        });
    }
    FileEditPlan::new(
        PathBuf::from(ctx.source_path),
        ctx.source_text,
        source_edits,
    )
}

fn build_external_file_plans(
    ctx: AssemblyContext<'_>,
    cross_refs: &CrossRefPlan,
) -> Result<Vec<FileEditPlan>, KibanError> {
    let mut external_edits: BTreeMap<String, Vec<ByteEdit>> = BTreeMap::new();
    if let Some((parent_path, mod_decl)) = &cross_refs.external_parent_mod
        && let Some(parent_src) = ctx.workspace_sources.get(parent_path)
    {
        external_edits
            .entry(parent_path.clone())
            .or_default()
            .push(rust_mod_insertion_edit(parent_src, mod_decl));
    }

    if ctx.config.update_callers {
        let direct_moved: BTreeSet<String> = ctx
            .moved_decls
            .iter()
            .filter(|decl| !decl.is_inherent_impl)
            .filter(|decl| !cross_refs.reexported_names.contains(&decl.name))
            .map(|decl| decl.name.clone())
            .collect();
        let caller_updates = plan_caller_updates(
            ctx.lang,
            ctx.source_path,
            ctx.target_path,
            &direct_moved,
            ctx.workspace_sources,
        );
        for (path, edits) in caller_updates {
            external_edits.entry(path).or_default().extend(edits);
        }
    }

    let mut plans = Vec::with_capacity(external_edits.len());
    for (ext_path, edits) in external_edits {
        if let Some(orig) = ctx.workspace_sources.get(&ext_path) {
            plans.push(FileEditPlan::new(PathBuf::from(&ext_path), orig, edits)?);
        }
    }
    Ok(plans)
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

fn render_moved_decls(
    source_text: &str,
    moved_decls: &[&TopLevelDecl],
    vis_prefixes: &BTreeMap<String, String>,
) -> String {
    let mut blocks = Vec::with_capacity(moved_decls.len());
    for decl in moved_decls {
        let raw_decl = source_text
            .get(decl.full_start..decl.end_byte)
            .unwrap_or("");
        let rendered = if !decl.is_inherent_impl
            && let Some(prefix) = vis_prefixes.get(&decl.name)
        {
            let rel_decl = decl.decl_start.saturating_sub(decl.full_start);
            let before = raw_decl.get(..rel_decl).unwrap_or("");
            let after = raw_decl.get(rel_decl..).unwrap_or(raw_decl);
            format!("{before}{prefix}{after}")
        } else {
            raw_decl.to_owned()
        };
        blocks.push(rendered.trim_end().to_owned());
    }
    join_paragraphs(&blocks)
}

fn join_paragraphs(sections: &[String]) -> String {
    let mut out = String::new();
    for section in sections {
        if !out.is_empty() {
            let _ = writeln!(out);
        }
        let _ = writeln!(out, "{section}");
    }
    out.trim_end().to_owned()
}

fn render_new_target_file(
    lang: Language,
    source_text: &str,
    target_path: &str,
    copied_header: Option<&str>,
    target_imports: &[String],
    moved_blocks: &str,
) -> String {
    let mut sections: Vec<String> = Vec::new();
    if let Some(hdr) = copied_header
        && !hdr.trim().is_empty()
    {
        sections.push(hdr.trim_end().to_owned());
    }

    if lang == Language::Go {
        let pkg = extract_go_package_line(source_text, target_path);
        sections.push(pkg);
        if !target_imports.is_empty() {
            sections.push(render_go_import_block(target_imports));
        }
    } else if !target_imports.is_empty() {
        sections.push(target_imports.join("\n"));
    }

    if !moved_blocks.is_empty() {
        sections.push(moved_blocks.to_owned());
    }

    let mut out = join_paragraphs(&sections);
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn build_existing_target_plan(
    lang: Language,
    target_path: &str,
    existing_text: &str,
    existing_tree: &Tree,
    target_imports: &[String],
    moved_blocks: &str,
) -> Result<FileEditPlan, KibanError> {
    let mut edits = Vec::new();
    if !target_imports.is_empty() {
        let imp_spans = import_statement_spans(existing_tree, lang);
        let first_decl_full_start = list_top_level_decls(existing_tree, existing_text, lang)
            .iter()
            .map(|decl| decl.full_start)
            .min()
            .unwrap_or(existing_text.len());
        let insert_at = imp_spans.last().map_or_else(
            || existing_target_import_anchor(lang, existing_text, first_decl_full_start),
            |&(_, end)| consume_single_newline(existing_text, end),
        );
        let rendered_imports = if lang == Language::Go {
            render_go_import_block(target_imports)
        } else {
            target_imports.join("\n")
        };
        let mut replacement = String::new();
        if insert_at > 0
            && existing_text
                .as_bytes()
                .get(insert_at - 1)
                .is_none_or(|&b| b != b'\n')
        {
            let _ = writeln!(replacement);
        }
        let _ = writeln!(replacement, "{rendered_imports}");
        if imp_spans.is_empty() && insert_at < existing_text.len() {
            let _ = writeln!(replacement);
        }
        edits.push(ByteEdit {
            start: insert_at,
            end: insert_at,
            replacement,
        });
    }

    let append_at = existing_text.len();
    let mut append_text = String::new();
    let trailing_newlines = existing_text
        .bytes()
        .rev()
        .take_while(|&b| b == b'\n')
        .count();
    if !existing_text.is_empty() && trailing_newlines < 2 {
        for _ in trailing_newlines..2 {
            let _ = writeln!(append_text);
        }
    }
    let _ = writeln!(append_text, "{moved_blocks}");
    edits.push(ByteEdit {
        start: append_at,
        end: append_at,
        replacement: append_text,
    });

    FileEditPlan::new(PathBuf::from(target_path), existing_text, edits)
}

fn existing_target_import_anchor(
    lang: Language,
    text: &str,
    first_decl_full_start: usize,
) -> usize {
    if lang == Language::Go {
        let mut offset = 0usize;
        for raw_line in text.split_inclusive('\n') {
            offset += raw_line.len();
            if raw_line.trim().starts_with("package ") {
                return offset.min(first_decl_full_start);
            }
        }
    }
    let mut anchor = 0usize;
    let mut cursor = 0usize;
    let mut attr_depth = 0usize;
    for (line_idx, raw_line) in text.split_inclusive('\n').enumerate() {
        let trimmed = raw_line.trim();
        let line_end = cursor + raw_line.len();
        match (
            attr_depth > 0,
            lang == Language::Rust && trimmed.starts_with("#!["),
        ) {
            (true, _) => {
                attr_depth = advance_rust_attr_depth(trimmed, attr_depth);
                if attr_depth == 0 {
                    anchor = line_end;
                }
            }
            (false, true) => {
                attr_depth = advance_rust_attr_depth(trimmed, 0);
                if attr_depth == 0 {
                    anchor = line_end;
                }
            }
            (false, false)
                if trimmed.is_empty() || is_true_header_line(trimmed, line_idx, lang) =>
            {
                anchor = line_end;
            }
            (false, false) => break,
        }
        cursor = line_end;
    }
    anchor.min(first_decl_full_start)
}

fn is_true_header_line(trimmed: &str, line_idx: usize, lang: Language) -> bool {
    let is_doc_comment = trimmed.starts_with("///") || trimmed.starts_with("/**");
    let is_shebang = line_idx == 0 && trimmed.starts_with("#!") && !trimmed.starts_with("#![");
    let is_rust_inner_doc = lang == Language::Rust && trimmed.starts_with("//!");
    let is_ts_directive = matches!(lang, Language::TypeScript | Language::Tsx)
        && matches!(
            trimmed.trim_end_matches(';'),
            r#""use strict""#
                | "'use strict'"
                | r#""use client""#
                | "'use client'"
                | r#""use server""#
                | "'use server'"
        );
    let is_license = trimmed.starts_with("//") && is_license_or_spdx_comment(trimmed);
    !is_doc_comment && (is_shebang || is_rust_inner_doc || is_ts_directive || is_license)
}

fn is_license_or_spdx_comment(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    trimmed.contains("SPDX-License-Identifier")
        || lower.contains("copyright")
        || lower.contains("license")
        || trimmed.starts_with("//go:build")
        || trimmed.starts_with("// +build")
        || trimmed.starts_with("//+build")
}

fn compute_source_insert_pos(
    lang: Language,
    source_text: &str,
    last_import_end: Option<usize>,
    first_decl_full_start: usize,
) -> usize {
    if let Some(end) = last_import_end {
        return end;
    }
    existing_target_import_anchor(lang, source_text, first_decl_full_start)
}

fn extract_go_package_line(source_text: &str, target_path: &str) -> String {
    for line in source_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("package ") {
            return trimmed.to_owned();
        }
    }
    let pkg_name = Path::new(target_path)
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("main");
    format!("package {pkg_name}")
}

fn consume_single_newline(source: &str, pos: usize) -> usize {
    let rest = source.get(pos..).unwrap_or("");
    if rest.starts_with("\r\n") {
        pos + 2
    } else if rest.starts_with('\n') {
        pos + 1
    } else {
        pos
    }
}

fn consume_decl_trailing_space(source: &str, end: usize) -> usize {
    let mut cur = consume_single_newline(source, end);
    let rest = source.get(cur..).unwrap_or("");
    if rest.starts_with("\r\n") {
        cur += 2;
    } else if rest.starts_with('\n') {
        cur += 1;
    }
    cur
}

fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}
