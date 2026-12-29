//! Lazy code actions for duplicate hits.

use std::{collections::BTreeMap, fs, path::Path};

use kiban_core::{
    diagnostic::{Diagnostic as KibanDiagnostic, Span},
    plan::Plan,
};
use kiban_duplicates::{
    DUPLICATES_RULE,
    refactor::{CloneSite, PlacementCandidate, RefactorConfig, plan_extract_refactor},
};
use kiban_syntax::lang::Language;

use crate::lsp::{
    convert::{edit_plan_to_workspace_edit, ranges_overlap, span_to_range, to_lsp_diagnostic},
    proto::{
        CODE_ACTION_KIND_REFACTOR_EXTRACT, CodeAction, CodeActionResolveToken, Range, Uri,
        WorkspaceEdit,
    },
};

/// Lists extract actions for duplicate hits.
pub(super) fn duplicate_extract_actions(
    repo_root: &Path,
    uri: &Uri,
    source: &str,
    diagnostics: &[KibanDiagnostic],
    requested_range: Range,
) -> Vec<CodeAction> {
    let content_hash = blake3::hash(source.as_bytes()).to_hex().to_string();
    let mut actions = Vec::new();
    for (idx, diag) in diagnostics.iter().enumerate() {
        if diag.rule_id != DUPLICATES_RULE || diag.related.is_empty() {
            continue;
        }
        let diag_range = span_to_range(source, diag);
        if !ranges_overlap(diag_range, requested_range) {
            continue;
        }
        let lsp_diag = to_lsp_diagnostic(repo_root, source, diag);
        actions.push(CodeAction {
            title: "Extract shared helper across duplicate sites".to_owned(),
            action_category: Some(CODE_ACTION_KIND_REFACTOR_EXTRACT.to_owned()),
            diagnostics: lsp_diag.map(|item| vec![item]),
            is_preferred: Some(false),
            edit: None,
            resolve_token: Some(CodeActionResolveToken {
                uri: uri.clone(),
                expected_content_hash: content_hash.clone(),
                diagnostic_index: Some(idx),
                action_category: Some(CODE_ACTION_KIND_REFACTOR_EXTRACT.to_owned()),
                extract_rel_path: None,
                extract_symbols: None,
                extract_target_path: None,
            }),
        });
    }
    actions
}

/// Turns a duplicate action into file edits.
pub(super) fn resolve_duplicate_extract_action(
    repo_root: &Path,
    plan: &Plan,
    open_buffers: &BTreeMap<String, String>,
    rel_path: &str,
    source: &str,
    diagnostics: &[KibanDiagnostic],
    mut action: CodeAction,
) -> CodeAction {
    action.edit = resolve_duplicate_extract_edit(
        repo_root,
        plan,
        open_buffers,
        rel_path,
        source,
        diagnostics,
        &action,
    );
    action
}

fn resolve_duplicate_extract_edit(
    repo_root: &Path,
    plan: &Plan,
    open_buffers: &BTreeMap<String, String>,
    rel_path: &str,
    source: &str,
    diagnostics: &[KibanDiagnostic],
    action: &CodeAction,
) -> Option<WorkspaceEdit> {
    let token = action.resolve_token.as_ref()?;
    let current_hash = blake3::hash(source.as_bytes()).to_hex();
    let diag = (current_hash.as_str() == token.expected_content_hash.as_str())
        .then(|| diagnostics.get(token.diagnostic_index?))
        .flatten()
        .filter(|d| d.rule_id == DUPLICATES_RULE && !d.related.is_empty())?;
    let lang = Language::detect(Path::new(rel_path), source.as_bytes())?;
    let mut sources = open_buffers.clone();
    sources.insert(rel_path.to_owned(), source.to_owned());

    let mut sites = Vec::with_capacity(1 + diag.related.len());
    sites.push(build_clone_site(rel_path, lang, source, diag.span)?);
    for rel in &diag.related {
        let peer_src = if let Some(cached) = sources.get(&rel.path) {
            cached.clone()
        } else {
            let loaded = fs::read_to_string(repo_root.join(&rel.path)).ok()?;
            sources.insert(rel.path.clone(), loaded.clone());
            loaded
        };
        let peer_lang = Language::detect(Path::new(&rel.path), peer_src.as_bytes())?;
        if peer_lang != lang {
            return None;
        }
        sites.push(build_clone_site(&rel.path, peer_lang, &peer_src, rel.span)?);
    }

    let placements: Vec<PlacementCandidate> = sites
        .iter()
        .map(|site| PlacementCandidate {
            path: site.path.clone(),
            fan_in: 0,
            introduces_cycle: false,
        })
        .collect();
    let cfg = RefactorConfig::from_plan(plan).unwrap_or_default();
    let outcome =
        plan_extract_refactor("extracted_shared_helper", &sites, &placements, &cfg).ok()?;
    let edit_plan = outcome.applicable.then_some(outcome.edit_plan).flatten()?;
    Some(edit_plan_to_workspace_edit(repo_root, &sources, &edit_plan))
}

fn build_clone_site(rel_path: &str, lang: Language, source: &str, span: Span) -> Option<CloneSite> {
    let (byte_start, byte_end) = resolve_span_bytes(source, span)?;
    let post_end = (byte_end + 1024).min(source.len());
    let post_region_source = source
        .get(byte_end..source.floor_char_boundary(post_end))
        .unwrap_or("")
        .to_owned();
    Some(CloneSite {
        path: rel_path.to_owned(),
        lang,
        source: source.to_owned(),
        byte_start,
        byte_end,
        post_region_source,
    })
}

fn resolve_span_bytes(source: &str, span: Span) -> Option<(usize, usize)> {
    if span.byte_end > span.byte_start && span.byte_end <= source.len() {
        return Some((span.byte_start, span.byte_end));
    }
    let start = line_col_to_byte(source, span.line, span.column);
    let end = line_col_to_byte(source, span.end_line, span.end_column);
    (end > start && end <= source.len()).then_some((start, end))
}

fn line_col_to_byte(source: &str, line_one_based: usize, col_one_based: usize) -> usize {
    let target_line = line_one_based.saturating_sub(1);
    let target_col = col_one_based.saturating_sub(1);
    let mut cur_line = 0usize;
    let mut cur_col = 0usize;
    for (byte_idx, ch) in source.char_indices() {
        if cur_line == target_line && cur_col >= target_col {
            return byte_idx;
        }
        if ch == '\n' {
            if cur_line == target_line {
                return byte_idx;
            }
            cur_line += 1;
            cur_col = 0;
        } else {
            cur_col += 1;
        }
    }
    source.len()
}
