//! Lazy code actions for duplicate hits.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_core::{
    cache::DuplicateFragment,
    diagnostic::{Diagnostic as KibanDiagnostic, Span},
    plan::Plan,
};
use kiban_duplicates::{
    CloneCluster, DUPLICATES_RULE, detect_clone_clusters, extract_fragments,
    refactor::{CloneSite, PlacementCandidate, RefactorConfig, plan_extract_refactor},
};
use kiban_syntax::{Parser, lang::Language};

use crate::{
    commands::{
        lsp_bridge::resolve_contained_file,
        refactor::{enclosing_block_end, resolve_duplicate_config},
    },
    lsp::{
        convert::{edit_plan_to_workspace_edit, ranges_overlap, span_to_range, to_lsp_diagnostic},
        proto::{
            CODE_ACTION_KIND_REFACTOR_EXTRACT, CodeAction, CodeActionResolveToken, Range, Uri,
            WorkspaceEdit,
        },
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
    let (sources, peer_paths) =
        load_candidate_sources(repo_root, open_buffers, rel_path, source, diag, lang)?;
    let cluster = detect_fresh_cluster(&sources, lang, plan, rel_path, diag.span, &peer_paths)?;
    let (sites, placements) = build_fresh_clone_sites(&cluster, &sources, lang)?;
    let cfg = RefactorConfig::from_plan(plan).unwrap_or_default();
    let outcome =
        plan_extract_refactor("extracted_shared_helper", &sites, &placements, &cfg).ok()?;
    let edit_plan = outcome.applicable.then_some(outcome.edit_plan).flatten()?;
    Some(edit_plan_to_workspace_edit(repo_root, &sources, &edit_plan))
}

fn load_candidate_sources(
    repo_root: &Path,
    open_buffers: &BTreeMap<String, String>,
    rel_path: &str,
    source: &str,
    diag: &KibanDiagnostic,
    lang: Language,
) -> Option<(BTreeMap<String, String>, BTreeSet<String>)> {
    let mut sources = BTreeMap::new();
    sources.insert(rel_path.to_owned(), source.to_owned());
    let mut peer_paths = BTreeSet::new();
    for rel in &diag.related {
        peer_paths.insert(rel.path.clone());
        if sources.contains_key(&rel.path) {
            continue;
        }
        let peer_src = if let Some(cached) = open_buffers.get(&rel.path) {
            cached.clone()
        } else {
            let resolved = resolve_contained_file(repo_root, &rel.path).ok()?;
            fs::read_to_string(resolved).ok()?
        };
        if Language::detect(Path::new(&rel.path), peer_src.as_bytes()) != Some(lang) {
            return None;
        }
        sources.insert(rel.path.clone(), peer_src);
    }
    Some((sources, peer_paths))
}

fn detect_fresh_cluster(
    sources: &BTreeMap<String, String>,
    lang: Language,
    plan: &Plan,
    rel_path: &str,
    diag_span: Span,
    peer_paths: &BTreeSet<String>,
) -> Option<CloneCluster> {
    let dup_cfg = resolve_duplicate_config(plan).ok()?;
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).ok()?;
    let mut owned_frags: Vec<(&str, Vec<DuplicateFragment>)> = Vec::with_capacity(sources.len());
    for (path, text) in sources {
        let Some(tree) = parser.parse(text, None) else {
            continue;
        };
        let frags = extract_fragments(path, lang, &tree, text.as_bytes(), &dup_cfg);
        if !frags.is_empty() {
            owned_frags.push((path.as_str(), frags));
        }
    }
    let frag_refs: Vec<(&str, &[DuplicateFragment])> = owned_frags
        .iter()
        .map(|(path, frags)| (*path, frags.as_slice()))
        .collect();
    let clusters = detect_clone_clusters(&frag_refs, &dup_cfg);
    clusters
        .into_iter()
        .filter(|cluster| {
            let has_primary = cluster
                .sites
                .iter()
                .any(|site| site.path == rel_path && spans_overlap_lines(site.span, diag_span));
            let has_peer = cluster
                .sites
                .iter()
                .any(|site| peer_paths.contains(&site.path));
            has_primary && has_peer
        })
        .max_by_key(|cluster| {
            cluster
                .sites
                .iter()
                .filter(|site| site.path == rel_path && spans_overlap_lines(site.span, diag_span))
                .map(|site| site.metrics.tokens)
                .max()
                .unwrap_or(0)
        })
}

fn build_fresh_clone_sites(
    cluster: &CloneCluster,
    sources: &BTreeMap<String, String>,
    lang: Language,
) -> Option<(Vec<CloneSite>, Vec<PlacementCandidate>)> {
    let mut parser = Parser::new();
    let mut sites = Vec::with_capacity(cluster.sites.len());
    let mut placements = Vec::with_capacity(cluster.sites.len());
    for site in &cluster.sites {
        let src = sources.get(&site.path)?;
        let byte_start = site.span.byte_start;
        let byte_end = site.span.byte_end;
        if byte_start >= byte_end || byte_end > src.len() {
            return None;
        }
        let block_end = enclosing_block_end(&mut parser, lang, src, byte_start, byte_end);
        sites.push(CloneSite {
            path: site.path.clone(),
            lang,
            source: src.clone(),
            byte_start,
            byte_end,
            post_region_source: src.get(byte_end..block_end).unwrap_or("").to_owned(),
        });
        placements.push(PlacementCandidate {
            path: site.path.clone(),
            fan_in: 0,
            introduces_cycle: false,
        });
    }
    (sites.len() >= 2).then_some((sites, placements))
}

fn spans_overlap_lines(a: Span, b: Span) -> bool {
    a.line <= b.end_line && b.line <= a.end_line
}
