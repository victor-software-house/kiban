//! Build edit plans and target file text for extract-to-file.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use kiban_core::{
    error::KibanError,
    plan::{ByteEdit, EditPlan, ExtractToFileConfig, FileEditPlan},
};
use kiban_syntax::{Tree, lang::Language};

use super::{
    ExtractFilePlanResult, OFFLINE_EXTRACT_CONFIDENCE, TopLevelDecl,
    callers::plan_caller_updates,
    decls::{import_statement_spans, list_top_level_decls},
    imports::{ImportSplitPlan, render_go_import_block},
    visibility::{CrossRefPlan, advance_rust_attr_depth, rust_mod_insertion_edit},
};

#[derive(Clone, Copy)]
pub(super) struct AssemblyContext<'a> {
    pub(super) lang: Language,
    pub(super) source_path: &'a str,
    pub(super) target_path: &'a str,
    pub(super) source_text: &'a str,
    pub(super) existing_target: Option<(&'a str, &'a Tree)>,
    pub(super) first_decl_start: usize,
    pub(super) moved_decls: &'a [&'a TopLevelDecl],
    pub(super) workspace_sources: &'a BTreeMap<String, String>,
    pub(super) config: &'a ExtractToFileConfig,
}

pub(super) fn assemble_extract_outcome(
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
